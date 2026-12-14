import { readTemplates, type DraftMember } from '../services/teamTemplates'
import { SelectField } from './SelectField'
import { AgentModelPicker } from './AgentModelPicker'
import { useCallback, useEffect, useId, useMemo, useState } from 'react'
import {
  ArrowUp,
  ChevronRight,
  Folder,
  FolderGit2,
  FolderOpen,
  FolderPlus,
  Loader2,
  MessageSquarePlus,
  Plus,
  Search,
  Star,
  Trash2,
  X,
} from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import { getThemePreset } from '../theme/presets'
import type { AgentInfo } from '../types'
import { ROLE_PRESETS } from '../utils/format'
import { AgentBrandIcon, getAgentTone } from './AgentAvatar'

export { ROLE_PRESETS }

function sortAgents(agents: AgentInfo[]): AgentInfo[] {
  const rank = (name: string) => {
    if (name === 'codex') return 0
    if (name === 'agy') return 1
    if (name === 'claude') return 2
    return 10
  }
  return [...agents].sort((a, b) => {
    if (a.available !== b.available) return a.available ? -1 : 1
    return rank(a.name) - rank(b.name)
  })
}

function AgentPickerRow({
  agents,
  selected,
  isDark,
  onSelect,
}: {
  agents: AgentInfo[]
  selected: string
  isDark: boolean
  onSelect: (name: string) => void
}) {
  const ordered = useMemo(() => sortAgents(agents), [agents])
  return (
    <div className="flex flex-wrap gap-1.5">
      {ordered.map((a) => {
        const active = selected === a.name
        const tone = getAgentTone(a.name)
        return (
          <button
            key={a.name}
            type="button"
            disabled={!a.available}
            onClick={() => onSelect(a.name)}
            className="inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-[12px] font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-35"
            style={{
              backgroundColor: active
                ? isDark
                  ? tone.darkBg
                  : tone.lightBg
                : 'var(--bg-canvas)',
              borderColor: active
                ? isDark
                  ? tone.darkFg
                  : tone.lightFg
                : 'var(--border-subtle)',
              color: active
                ? isDark
                  ? tone.darkFg
                  : tone.lightFg
                : 'var(--text-secondary)',
            }}
            title={a.available ? `${a.label} (${a.binary})` : `未检测到 ${a.binary}`}
          >
            <AgentBrandIcon agent={a.name} className="h-3.5 w-3.5 shrink-0" />
            <span>{a.label}</span>
          </button>
        )
      })}
    </div>
  )
}

function TemplatePicker({ agents, single, onApply }: {
  agents: AgentInfo[]
  single?: boolean
  onApply: (members: DraftMember[]) => void
}) {
  const endpoint = useAppStore((s) => s.client?.baseURL)
  const templates = useMemo(() => {
    if (!endpoint) return []
    try { return readTemplates(endpoint).filter((t) => !single || t.members.length === 1) } catch { return [] }
  }, [endpoint, single])
  if (!templates.length) return null
  const label = single ? '套用角色模板' : '套用角色或团队模板'
  return (
    <SelectField label={label} value="" options={[
      { value: '', label, disabled: true },
      ...templates.map((t) => {
        const missing = t.members.find((m) => !agents.some((a) => a.name === m.agent && a.available))
        return {
          value: t.id, label: t.name, disabled: Boolean(missing),
          detail: missing ? missing.agent + ' 不可用' : t.members.map((m) => m.role || m.agent).join(' · '),
        }
      }),
    ]} onChange={(id) => {
      const template = templates.find((t) => t.id === id)
      if (template) onApply(template.members)
    }} />
  )
}

export function MemberListEditor({
  editingTemplate,
  agents,
  members,
  isDark,
  onChange,
}: {
  agents: AgentInfo[]
  members: DraftMember[]
  editingTemplate?: boolean
  isDark: boolean
  onChange: (next: DraftMember[]) => void
}) {
  const ordered = useMemo(() => sortAgents(agents), [agents])
  const available = ordered.filter((a) => a.available)

  const updateMember = (idx: number, patch: Partial<DraftMember>) => {
    onChange(
      members.map((m, i) => {
        if (i === idx) return { ...m, ...patch }
        if (patch.isLead) return { ...m, isLead: false }
        return m
      }),
    )
  }

  const addMember = () => {
    const used = new Set(members.map((m) => m.agent))
    const nextAgent =
      available.find((a) => !used.has(a.name))?.name ??
      available[0]?.name ??
      ordered[0]?.name ??
      'codex'
    onChange([
      ...members,
      {
        key: `m-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        agent: nextAgent,
        role: '',
        roleDesc: '',
        isLead: false,
      },
    ])
  }

  const removeMember = (idx: number) => {
    if (members.length <= 1) return
    onChange(members.filter((_, i) => i !== idx))
  }

  return (
    <div className="space-y-2.5">
      {!editingTemplate && <TemplatePicker agents={agents} onApply={onChange} />}
      <div className="flex items-center justify-between">
        <label className="text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
          成员与角色
        </label>
        <button
          type="button"
          onClick={addMember}
          className="inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-[11.5px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
          style={{ color: 'var(--accent)' }}
        >
          <Plus className="h-3.5 w-3.5" />
          <span>添加成员</span>
        </button>
      </div>

      <div className={editingTemplate ? 'space-y-2.5' : 'max-h-[340px] space-y-2.5 overflow-y-auto pr-0.5'}>
        {members.map((m, idx) => (
          <div
            key={m.key}
            className="space-y-2.5 rounded-xl border p-3"
            style={{
              backgroundColor: 'var(--bg-surface, var(--bg-panel))',
              borderColor: m.isLead ? 'var(--accent)' : 'var(--border-subtle)',
            }}
          >
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11px] font-medium" style={{ color: 'var(--text-muted)' }}>
                {members.length > 1 ? `成员 ${idx + 1}` : '选择 Agent'}
              </span>
              <div className="flex items-center gap-1">
                {members.length > 1 && (
                  <button
                    type="button"
                    onClick={() => updateMember(idx, { isLead: !m.isLead })}
                    className="inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[10.5px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
                    style={{
                      borderColor: m.isLead ? 'var(--accent)' : 'var(--border-subtle)',
                      backgroundColor: m.isLead ? 'var(--accent-soft)' : 'var(--bg-canvas)',
                      color: m.isLead ? 'var(--accent)' : 'var(--text-muted)',
                    }}
                    title="设为主责后，不 @ 时默认由该成员接单并统筹分工"
                  >
                    <Star className={`h-3 w-3 ${m.isLead ? 'fill-amber-500 text-amber-500' : ''}`} />
                    <span>{m.isLead ? '主责' : '设为主责'}</span>
                  </button>
                )}
                {members.length > 1 && (
                  <button
                    type="button"
                    onClick={() => removeMember(idx)}
                    className="rounded-md p-1 transition-colors hover:bg-rose-500/10 hover:text-rose-500"
                    style={{ color: 'var(--text-muted)' }}
                    title="移除该成员"
                  >
                    <Trash2 className="h-3.5 w-3.5" />
                  </button>
                )}
              </div>
            </div>

            <AgentPickerRow
              agents={editingTemplate && available.length ? available : agents}
              selected={m.agent}
              isDark={isDark}
              onSelect={(agent) => { if (agent !== m.agent) updateMember(idx, { agent, model: '', effort: '' }) }}
            />

            <AgentModelPicker agent={m.agent} value={m.model ?? ''} effort={m.effort} columns={editingTemplate}
              onChange={(model, effort) => updateMember(idx, { model, effort })} />

            {/* Role Presets + Name + Responsibility */}
            <div className="space-y-1.5">
              <div className="flex flex-wrap items-center gap-1">
                {ROLE_PRESETS.map((p) => {
                  const picked = m.role === p.role
                  return (
                    <button
                      key={p.role}
                      type="button"
                      onClick={() =>
                        updateMember(idx, {
                          role: picked ? '' : p.role,
                          roleDesc: picked ? '' : p.desc,
                        })
                      }
                      className="rounded-full border px-2 py-0.5 text-[10.5px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
                      style={{
                        borderColor: picked ? 'var(--accent)' : 'var(--border-subtle)',
                        backgroundColor: picked ? 'var(--accent-soft)' : 'var(--bg-canvas)',
                        color: picked ? 'var(--accent)' : 'var(--text-secondary)',
                      }}
                    >
                      {p.role}
                    </button>
                  )
                })}
              </div>

              <div className="grid grid-cols-1 gap-1.5 sm:grid-cols-3">
                <input
                  value={m.role}
                  onChange={(e) => updateMember(idx, { role: e.target.value })}
                  placeholder="角色名（可选）"
                  className="rounded-lg border px-2.5 py-1.5 text-[12px] outline-none focus:border-[var(--accent)]"
                  style={{
                    backgroundColor: 'var(--bg-canvas)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-primary)',
                  }}
                />
                <input
                  value={m.roleDesc}
                  onChange={(e) => updateMember(idx, { roleDesc: e.target.value })}
                  placeholder="职责说明（可选，如 负责接口设计与代码实现）"
                  className="rounded-lg border px-2.5 py-1.5 text-[12px] outline-none focus:border-[var(--accent)] sm:col-span-2"
                  style={{
                    backgroundColor: 'var(--bg-canvas)',
                    borderColor: 'var(--border-subtle)',
                    color: 'var(--text-primary)',
                  }}
                />
              </div>
            </div>
          </div>
        ))}
      </div>
    </div>
  )
}

/** Clean Visual Server-Backed Directory Picker (works in Web & Desktop, zero manual path typing) */
function DirectoryPickerModal({
  initialPath = '',
  onSelect,
  onClose,
}: {
  initialPath?: string
  onSelect: (dirPath: string) => void
  onClose: () => void
}) {
  const { client } = useAppStore()
  const [curPath, setCurPath] = useState('')
  const [parentPath, setParentPath] = useState('')
  const [homePath, setHomePath] = useState('')
  const [dirs, setDirs] = useState<Array<{ name: string; path: string; is_git_repo?: boolean }>>([])
  const [selectedPath, setSelectedPath] = useState('')
  const [filter, setFilter] = useState('')
  const [loading, setLoading] = useState(true)
  const [err, setErr] = useState<string | null>(null)

  const browse = useCallback(
    async (targetPath: string) => {
      if (!client) return
      setLoading(true)
      setErr(null)
      try {
        const res = await client.listDirs(targetPath)
        setCurPath(res.path)
        setParentPath(res.parent || '')
        setHomePath(res.home || '')
        setDirs(res.dirs ?? [])
        setSelectedPath('')
        setFilter('')
      } catch (ex) {
        setErr(ex instanceof Error ? ex.message : String(ex))
      } finally {
        setLoading(false)
      }
    },
    [client],
  )

  useEffect(() => {
    void browse(initialPath)
  }, [browse, initialPath])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation()
        onClose()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [onClose])

  const breadcrumbs = useMemo(() => {
    if (!curPath) return []
    const isHomePrefix = homePath && (curPath === homePath || curPath.startsWith(homePath + '/'))
    const items: Array<{ label: string; path: string }> = []
    if (isHomePrefix) {
      items.push({ label: '~', path: homePath })
      const rest = curPath.slice(homePath.length).replace(/^\/+/, '')
      if (rest) {
        let acc = homePath
        for (const seg of rest.split('/')) {
          acc += '/' + seg
          items.push({ label: seg, path: acc })
        }
      }
    } else {
      items.push({ label: '/', path: '/' })
      const rest = curPath.replace(/^\/+/, '')
      if (rest) {
        let acc = ''
        for (const seg of rest.split('/')) {
          acc += '/' + seg
          items.push({ label: seg, path: acc })
        }
      }
    }
    return items
  }, [curPath, homePath])

  const filteredDirs = useMemo(() => {
    const q = filter.trim().toLowerCase()
    if (!q) return dirs
    return dirs.filter((d) => d.name.toLowerCase().includes(q))
  }, [dirs, filter])

  const effectiveTarget = selectedPath || curPath

  return (
    <div
      className="fixed inset-0 z-[60] flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        className="aio-modal flex w-full max-w-[500px] flex-col overflow-hidden rounded-2xl"
        style={{ backgroundColor: 'var(--bg-elevated)' }}
        onClick={(e) => e.stopPropagation()}
      >
        {/* Header */}
        <div
          className="flex items-center justify-between border-b px-4 py-3"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div className="flex items-center gap-2 text-[13.5px] font-semibold" style={{ color: 'var(--text-primary)' }}>
            <FolderOpen className="h-4 w-4" style={{ color: 'var(--accent)' }} />
            <span>选择本地工作空间目录</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1 transition-colors hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* Breadcrumbs + Up + Filter */}
        <div
          className="space-y-2 border-b px-4 py-2.5"
          style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))', borderColor: 'var(--border-subtle)' }}
        >
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              disabled={!parentPath || loading}
              onClick={() => parentPath && void browse(parentPath)}
              className="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border transition-colors hover:bg-[var(--bg-hover)] disabled:opacity-35"
              style={{
                backgroundColor: 'var(--bg-canvas)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-secondary)',
              }}
              title="返回上一级"
            >
              <ArrowUp className="h-3.5 w-3.5" />
            </button>
            <div
              className="flex min-w-0 flex-1 items-center gap-0.5 overflow-x-auto rounded-lg border px-2 py-1 text-[12px]"
              style={{
                backgroundColor: 'var(--bg-canvas)',
                borderColor: 'var(--border-subtle)',
              }}
            >
              {breadcrumbs.map((b, i) => (
                <div key={b.path} className="flex shrink-0 items-center gap-0.5">
                  {i > 0 && <ChevronRight className="h-3 w-3 opacity-40" />}
                  <button
                    type="button"
                    onClick={() => void browse(b.path)}
                    className="rounded px-1 py-0.5 font-mono transition-colors hover:bg-[var(--bg-hover)]"
                    style={{
                      color: i === breadcrumbs.length - 1 ? 'var(--text-primary)' : 'var(--text-muted)',
                      fontWeight: i === breadcrumbs.length - 1 ? 600 : 400,
                    }}
                  >
                    {b.label}
                  </button>
                </div>
              ))}
            </div>
          </div>

          <div
            className="flex h-7.5 items-center gap-1.5 rounded-lg border px-2.5"
            style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
          >
            <Search className="h-3.5 w-3.5 shrink-0 opacity-50" style={{ color: 'var(--text-muted)' }} />
            <input
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              placeholder="筛选当前目录下的文件夹…"
              className="min-w-0 flex-1 bg-transparent text-[12px] outline-none placeholder:text-[var(--text-muted)]"
              style={{ color: 'var(--text-primary)' }}
            />
            {filter && (
              <button
                type="button"
                onClick={() => setFilter('')}
                className="rounded p-0.5 hover:bg-[var(--bg-hover)]"
                style={{ color: 'var(--text-muted)' }}
              >
                <X className="h-3 w-3" />
              </button>
            )}
          </div>
        </div>

        {/* Folder List */}
        <div
          className="h-64 overflow-y-auto p-2"
          style={{ backgroundColor: 'var(--bg-canvas)' }}
        >
          {loading ? (
            <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: 'var(--text-muted)' }}>
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>正在读取目录…</span>
            </div>
          ) : err ? (
            <div className="p-4 text-center text-xs text-rose-500">{err}</div>
          ) : filteredDirs.length === 0 ? (
            <div className="flex h-full flex-col items-center justify-center gap-1 text-xs" style={{ color: 'var(--text-muted)' }}>
              <span>{filter ? '没有匹配的文件夹' : '当前目录下无子文件夹'}</span>
              <span className="text-[11px] opacity-75">可直接点击下方「选择此目录」使用当前路径</span>
            </div>
          ) : (
            <div className="space-y-0.5">
              {filteredDirs.map((d) => {
                const isSelected = selectedPath === d.path
                return (
                  <div
                    key={d.path}
                    onClick={() => setSelectedPath(isSelected ? '' : d.path)}
                    onDoubleClick={() => void browse(d.path)}
                    className="group flex cursor-pointer items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-[12.5px] transition-colors"
                    style={{
                      backgroundColor: isSelected ? 'var(--accent-soft)' : 'transparent',
                      color: isSelected ? 'var(--accent)' : 'var(--text-primary)',
                    }}
                  >
                    <div className="flex min-w-0 items-center gap-2">
                      {d.is_git_repo ? (
                        <FolderGit2
                          className="h-4 w-4 shrink-0"
                          style={{ color: isSelected ? 'var(--accent)' : '#3b82f6' }}
                        />
                      ) : (
                        <Folder
                          className="h-4 w-4 shrink-0"
                          style={{ color: isSelected ? 'var(--accent)' : 'var(--text-muted)' }}
                        />
                      )}
                      <span className="truncate font-medium">{d.name}</span>
                      {d.is_git_repo && (
                        <span
                          className="shrink-0 rounded px-1.5 py-0.5 font-mono text-[10px]"
                          style={{
                            backgroundColor: 'var(--bg-surface, var(--bg-panel))',
                            color: 'var(--text-muted)',
                          }}
                        >
                          git
                        </span>
                      )}
                    </div>
                    <button
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation()
                        void browse(d.path)
                      }}
                      className="rounded-md p-1 opacity-55 transition-opacity hover:bg-[var(--bg-hover)] group-hover:opacity-100"
                      style={{ color: 'var(--text-secondary)' }}
                      title="进入该目录（也可双击）"
                    >
                      <ChevronRight className="h-3.5 w-3.5" />
                    </button>
                  </div>
                )
              })}
            </div>
          )}
        </div>

        {/* Footer */}
        <div
          className="flex items-center justify-between gap-3 border-t px-4 py-3"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div className="min-w-0 flex-1 truncate font-mono text-[11px]" style={{ color: 'var(--text-muted)' }} title={effectiveTarget}>
            {effectiveTarget || '未选择目录'}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg px-3 py-1.5 text-[12px] transition-colors hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-secondary)' }}
            >
              取消
            </button>
            <button
              type="button"
              disabled={!effectiveTarget}
              onClick={() => effectiveTarget && onSelect(effectiveTarget)}
              className="aio-btn-primary rounded-lg px-3.5 py-1.5 text-[12px] font-medium disabled:opacity-40"
            >
              选择此目录
            </button>
          </div>
        </div>
      </div>
    </div>
  )
}

function TaskGroupField({ value, onChange }: { value: string; onChange: (id: string) => void }) {
  const groups = useAppStore((state) => state.taskGroups)
  const id = useId()
  useEffect(() => {
    if (value && !groups.some((group) => group.id === value)) onChange('')
  }, [groups, value, onChange])
  if (!groups.length) return null
  return (
    <div className="min-w-0 sm:w-[35%]">
      <label htmlFor={id} className="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">任务分组</label>
      <SelectField id={id} label="任务分组" value={value} onChange={onChange}
        options={[{ value: '', label: '未分组' }, ...groups.map((g) => ({ value: g.id, label: g.name }))]} />
    </div>
  )
}

/** Workspace-bound Project Session Creation (Custom Dropdown + Visual Directory Picker) */
export function CreateTaskModal({
  defaultProjectId,
  onClose,
}: {
  defaultProjectId?: string
  onClose: () => void
}) {
  const { client, theme, projects, agents, refreshAll, selectContext, selectRunForTask } =
    useAppStore()
  const isDark = getThemePreset(theme).isDark
  const orderedAgents = useMemo(() => sortAgents(agents), [agents])
  const firstAgent =
    orderedAgents.find((a) => a.available)?.name ?? orderedAgents[0]?.name ?? 'codex'

  const [projectId, setProjectId] = useState(defaultProjectId || projects[0]?.id || '')
  const selectedProject = projects.find((p) => p.id === projectId)
  const [workMode, setWorkMode] = useState<'shared' | 'isolated' | 'local'>(() => {
    const m = selectedProject?.default_work_mode
    return m === 'isolated' || m === 'local' ? m : 'shared'
  })
  const [pickedDirPath, setPickedDirPath] = useState('')
  const workspaceFieldId = useId()
  const [showDirPicker, setShowDirPicker] = useState(false)
  const [title, setTitle] = useState('')
  const [groupId, setGroupId] = useState('')
  const [members, setMembers] = useState<DraftMember[]>(() => {
    if (selectedProject?.team && selectedProject.team.length > 0) {
      return selectedProject.team.map((tm, i) => ({
        key: `pt-${i}`,
        agent: tm.agent,
        role: tm.role || '',
        roleDesc: tm.role_desc || '',
        model: tm.model || '',
        effort: tm.effort || '',
        isLead: Boolean(tm.is_lead),
      }))
    }
    return [{ key: 'm-0', agent: firstAgent, role: '', roleDesc: '', isLead: false }]
  })
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  useEffect(() => {
    if (pickedDirPath) return
    const proj = projects.find((p) => p.id === projectId)
    if (!proj) return
    if (proj.default_work_mode === 'shared' || proj.default_work_mode === 'isolated' || proj.default_work_mode === 'local') {
      setWorkMode(proj.default_work_mode)
    }
    if (proj.team && proj.team.length > 0) {
      setMembers(
        proj.team.map((tm, i) => ({
          key: `pt-${proj.id}-${i}`,
          agent: tm.agent,
          role: tm.role || '',
          roleDesc: tm.role_desc || '',
          model: tm.model || '',
          effort: tm.effort || '',
          isLead: Boolean(tm.is_lead),
        })),
      )
    }
  }, [projectId, pickedDirPath, projects])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !showDirPicker) onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose, showDirPicker])

  const handleDirectoryPicked = (dirPath: string) => {
    setShowDirPicker(false)
    setErr(null)
    // If chosen directory already matches an existing workspace, select it directly!
    const norm = dirPath.replace(/\/+$/, '')
    const existing = projects.find((p) => p.repo_path.replace(/\/+$/, '') === norm)
    if (existing) {
      setProjectId(existing.id)
      setPickedDirPath('')
    } else {
      setPickedDirPath(norm)
    }
  }

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!client || members.length === 0 || busy) return
    if (!pickedDirPath && !projectId) {
      setErr('请选择一个工作空间目录')
      return
    }

    setBusy(true)
    setErr(null)
    try {
      let targetProjId = projectId
      let git = selectedProject?.is_git_repo || selectedProject?.is_multi_repo
      if (pickedDirPath) {
        const createdProj = await client.addProject({
          repo_path: pickedDirPath,
        })
        targetProjId = createdProj.id
        git = createdProj.is_git_repo || createdProj.is_multi_repo
      }

      const res = await client.createTask({
        project_id: targetProjId,
        title: title.trim(),
        group_id: groupId || undefined,
        work_mode: git ? workMode : 'local',
        members: members.map((m, idx) => {
          const teamMember = selectedProject?.team?.[idx]
          const permMode = teamMember && teamMember.agent === m.agent ? teamMember.perm_mode : undefined
          return {
            agent: m.agent,
            role: m.role.trim() || undefined,
            model: m.model?.trim() || undefined,
            effort: m.effort || undefined,
            role_desc: m.roleDesc.trim() || undefined,
            perm_mode: permMode || undefined,
            is_lead: members.length > 1 ? m.isLead : false,
          }
        }),
      })
      await refreshAll()
      if (res.runs?.[0]?.id) {
        selectRunForTask(res.task.id, res.runs[0].id)
      }
      selectContext(`task:${res.task.id}`)
      onClose()
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        className="aio-modal max-h-[92dvh] w-full max-w-[540px] overflow-y-auto rounded-2xl"
        style={{ backgroundColor: 'var(--bg-elevated)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div className="flex items-center gap-2 text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
            <FolderPlus className="h-4 w-4" style={{ color: 'var(--accent)' }} />
            <span>新项目会话</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 transition-colors hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form onSubmit={(e) => void submit(e)} className="space-y-4 px-5 py-4">
          <div className="space-y-1.5">
            <div className="flex items-center justify-between">
              <label htmlFor={workspaceFieldId} className="text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                工作空间
              </label>
              <button
                type="button"
                onClick={() => setShowDirPicker(true)}
                className="inline-flex items-center gap-1 text-[11.5px] font-medium hover:underline"
                style={{ color: 'var(--accent)' }}
              >
                <FolderOpen className="h-3.5 w-3.5" />
                <span>选择新目录</span>
              </button>
            </div>
            {projects.length || pickedDirPath ? (
              <SelectField
                id={workspaceFieldId}
                label="工作空间"
                value={pickedDirPath ? 'picked-directory' : projectId}
                options={[
                  ...(pickedDirPath ? [{ value: 'picked-directory', label: pickedDirPath.split('/').pop() || pickedDirPath, detail: pickedDirPath }] : []),
                  ...projects.map((p) => ({ value: p.id, label: p.name, detail: p.repo_path })),
                  { value: 'browse-directory', label: '浏览选择新目录…' },
                ]}
                onChange={(next) => {
                  if (next === 'browse-directory') setShowDirPicker(true)
                  else if (next !== 'picked-directory') {
                    setProjectId(next)
                    setPickedDirPath('')
                  }
                }}
              />
            ) : (
              <button id={workspaceFieldId} type="button" className="aio-select-trigger" onClick={() => setShowDirPicker(true)}>
                <FolderOpen className="h-4 w-4" />
                选择工作空间目录
              </button>
            )}
          </div>

          {/* Optional Session Title */}
          <div className="flex flex-col gap-3 sm:flex-row">
            <div className="min-w-0 flex-1">
              <label className="mb-1.5 block text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                会话名称（可选）
              </label>
              <input
                autoFocus
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                placeholder="留空则按第一条消息自动命名"
                className="w-full rounded-xl border px-3 py-2 text-[12.5px] outline-none focus:border-[var(--accent)]"
                style={{
                  backgroundColor: 'var(--bg-canvas)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-primary)',
                }}
              />
            </div>
            {(pickedDirPath || selectedProject?.is_git_repo || selectedProject?.is_multi_repo) && (
              <label className="flex flex-col gap-1 text-xs text-[var(--text-secondary)]">工作区
                <select className="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-2" value={workMode}
                  onChange={(ev) => setWorkMode(ev.target.value === 'isolated' ? 'isolated' : ev.target.value === 'local' ? 'local' : 'shared')}>
                  <option value="shared">独立任务分支 · 成员共享</option>
                  <option value="isolated">独立对比 · 每人一个分支</option>
                  <option value="local">直连当前目录 · 仅本地修改</option>
                </select>
                <small>{workMode === 'local' ? '包含本地未提交内容，不托管交付。' : '基于当前项目 HEAD，不复制未提交改动。非 Git 目录使用直连。'}</small>
              </label>
            )}
            <TaskGroupField value={groupId} onChange={setGroupId} />
          </div>

          {/* Members & Role Definition */}
          <MemberListEditor
            agents={agents}
            members={members}
            isDark={isDark}
            onChange={setMembers}
          />

          {err && (
            <div className="rounded-xl border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-500">
              {err}
            </div>
          )}

          <div
            className="flex items-center justify-end gap-2 border-t pt-3.5"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg px-3.5 py-1.5 text-[12.5px] transition-colors hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-secondary)' }}
            >
              取消
            </button>
            <button
              type="submit"
              disabled={busy || members.length === 0 || (!pickedDirPath && !projectId)}
              className="aio-btn-primary rounded-lg px-4 py-1.5 text-[12.5px] font-medium disabled:opacity-40"
            >
              {busy ? '创建中…' : '创建会话'}
            </button>
          </div>
        </form>
      </div>

      {showDirPicker && (
        <DirectoryPickerModal
          initialPath={pickedDirPath || (selectedProject ? selectedProject.repo_path.replace(/\/[^/]+$/, '') : '')}
          onSelect={handleDirectoryPicked}
          onClose={() => setShowDirPicker(false)}
        />
      )}
    </div>
  )
}

/** Dedicated Workspace-Free Chat Creation (Pure Discussion / Brainstorming) */
export function CreateFreeChatModal({ onClose }: { onClose: () => void }) {
  const { client, theme, agents, refreshAll, selectContext, selectRunForTask } = useAppStore()
  const isDark = getThemePreset(theme).isDark
  const orderedAgents = useMemo(() => sortAgents(agents), [agents])
  const firstAgent =
    orderedAgents.find((a) => a.available)?.name ?? orderedAgents[0]?.name ?? 'agy'

  const [title, setTitle] = useState('')
  const [groupId, setGroupId] = useState('')
  const [members, setMembers] = useState<DraftMember[]>([
    { key: 'fc-0', agent: firstAgent, role: '', roleDesc: '', isLead: false },
  ])
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!client || members.length === 0 || busy) return
    setBusy(true)
    setErr(null)
    try {
      const res = await client.createTask({
        free_chat: true,
        title: title.trim(),
        group_id: groupId || undefined,
        work_mode: 'local',
        members: members.map((m) => ({
          agent: m.agent,
          role: m.role.trim() || undefined,
          model: m.model?.trim() || undefined,
          effort: m.effort || undefined,
          role_desc: m.roleDesc.trim() || undefined,
          is_lead: members.length > 1 ? m.isLead : false,
        })),
      })
      await refreshAll()
      if (res.runs?.[0]?.id) {
        selectRunForTask(res.task.id, res.runs[0].id)
      }
      selectContext(`task:${res.task.id}`)
      onClose()
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        className="aio-modal max-h-[92dvh] w-full max-w-[520px] overflow-y-auto rounded-2xl"
        style={{ backgroundColor: 'var(--bg-elevated)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div className="flex items-center gap-2 text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
            <MessageSquarePlus className="h-4 w-4" style={{ color: 'var(--accent)' }} />
            <span>新自由对话</span>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 transition-colors hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form onSubmit={(e) => void submit(e)} className="space-y-4 px-5 py-4">
          <p className="text-[12px]" style={{ color: 'var(--text-muted)' }}>
            可以直接提问，也可以让 Agent 安装工具、配置电脑。修改项目代码时再指定项目。
          </p>

          <div className="flex flex-col gap-3 sm:flex-row">
            <div className="min-w-0 flex-1">
              <label className="mb-1.5 block text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
                对话名称（可选）
              </label>
              <input
                autoFocus
                value={title}
                onChange={(e) => setTitle(e.target.value)}
                placeholder="留空则按第一条消息自动命名"
                className="w-full rounded-xl border px-3 py-2 text-[12.5px] outline-none focus:border-[var(--accent)]"
                style={{
                  backgroundColor: 'var(--bg-canvas)',
                  borderColor: 'var(--border-subtle)',
                  color: 'var(--text-primary)',
                }}
              />
            </div>
            <TaskGroupField value={groupId} onChange={setGroupId} />
          </div>

          <MemberListEditor
            agents={agents}
            members={members}
            isDark={isDark}
            onChange={setMembers}
          />

          {err && (
            <div className="rounded-xl border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-500">
              {err}
            </div>
          )}

          <div
            className="flex items-center justify-end gap-2 border-t pt-3.5"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg px-3.5 py-1.5 text-[12.5px] transition-colors hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-secondary)' }}
            >
              取消
            </button>
            <button
              type="submit"
              disabled={busy || members.length === 0}
              className="aio-btn-primary rounded-lg px-4 py-1.5 text-[12.5px] font-medium disabled:opacity-40"
            >
              {busy ? '启动中…' : '开始对话'}
            </button>
          </div>
        </form>
      </div>
    </div>
  )
}

/** Add Another Agent Member Into an Existing Session */
export function AddAgentToTaskModal({
  taskId,
  taskTitle,
  onClose,
}: {
  taskId: string
  taskTitle: string
  onClose: () => void
}) {
  const { client, theme, agents, refreshAll, selectContext, selectRunForTask } = useAppStore()
  const isDark = getThemePreset(theme).isDark
  const orderedAgents = useMemo(() => sortAgents(agents), [agents])
  const firstAgent =
    orderedAgents.find((a) => a.available)?.name ?? orderedAgents[0]?.name ?? 'codex'

  const [selectedAgent, setSelectedAgent] = useState(firstAgent)
  const [model, setModel] = useState('')
  const [effort, setEffort] = useState('')
  const [role, setRole] = useState('')
  const [roleDesc, setRoleDesc] = useState('')
  const [busy, setBusy] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  const submit = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!client || !selectedAgent || busy) return
    setBusy(true)
    setErr(null)
    try {
      const res = await client.addTaskRuns(taskId, {
        agents: [selectedAgent],
        model: model.trim() || undefined,
        effort: effort || undefined,
        role: role.trim() || undefined,
        role_desc: roleDesc.trim() || undefined,
      })
      await refreshAll()
      const newRunId = res.runs?.[0]?.id
      if (newRunId) selectRunForTask(taskId, newRunId)
      selectContext(`task:${taskId}`)
      onClose()
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 backdrop-blur-xs"
      onClick={onClose}
    >
      <div
        className="aio-modal w-full max-w-[460px] overflow-hidden rounded-2xl"
        style={{ backgroundColor: 'var(--bg-elevated)' }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          className="flex items-center justify-between border-b px-5 py-3.5"
          style={{ borderColor: 'var(--border-subtle)' }}
        >
          <div className="min-w-0">
            <div className="flex items-center gap-2 text-[14px] font-semibold" style={{ color: 'var(--text-primary)' }}>
              <Plus className="h-4 w-4" style={{ color: 'var(--accent)' }} />
              <span>拉入新角色</span>
            </div>
            <div className="mt-0.5 truncate text-[11px]" style={{ color: 'var(--text-muted)' }}>
              加入「{taskTitle}」协同讨论与干活
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            className="rounded-lg p-1.5 transition-colors hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        <form onSubmit={(e) => void submit(e)} className="space-y-4 px-5 py-4">
          <TemplatePicker agents={agents} single onApply={([member]) => {
            setSelectedAgent(member.agent)
            setRole(member.role)
            setRoleDesc(member.roleDesc)
            setModel(member.model ?? '')
            setEffort(member.effort ?? '')
          }} />
          <div>
            <label className="mb-1.5 block text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
              选择 Agent
            </label>
            <AgentPickerRow
              agents={agents}
              selected={selectedAgent}
              isDark={isDark}
              onSelect={(name) => { if (name !== selectedAgent) { setModel(''); setEffort(''); setSelectedAgent(name) } }}
            />
          </div>
          <AgentModelPicker agent={selectedAgent} value={model} effort={effort} onChange={(model, effort) => { setModel(model); setEffort(effort) }} />

          <div>
            <label className="mb-1.5 block text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
              常用角色预设
            </label>
            <div className="flex flex-wrap gap-1.5">
              {ROLE_PRESETS.map((p) => {
                const picked = role === p.role
                return (
                  <button
                    key={p.role}
                    type="button"
                    onClick={() => {
                      setRole(picked ? '' : p.role)
                      setRoleDesc(picked ? '' : p.desc)
                    }}
                    className="rounded-full border px-2.5 py-0.5 text-[11.5px] font-medium transition-colors hover:bg-[var(--bg-hover)]"
                    style={{
                      borderColor: picked ? 'var(--accent)' : 'var(--border-subtle)',
                      backgroundColor: picked ? 'var(--accent-soft)' : 'var(--bg-canvas)',
                      color: picked ? 'var(--accent)' : 'var(--text-secondary)',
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
              角色名称（可选）
            </label>
            <input
              value={role}
              onChange={(e) => setRole(e.target.value)}
              placeholder="如：开发 / QA / 产品（留空则显示模型名）"
              className="w-full rounded-xl border px-3 py-2 text-[12.5px] outline-none focus:border-[var(--accent)]"
              style={{
                backgroundColor: 'var(--bg-canvas)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </div>

          <div>
            <label className="mb-1.5 block text-[11.5px] font-medium" style={{ color: 'var(--text-secondary)' }}>
              职责说明（可选）
            </label>
            <textarea
              rows={3}
              value={roleDesc}
              onChange={(e) => setRoleDesc(e.target.value)}
              placeholder="描述该角色负责做什么（如：负责编写接口代码与单元测试）"
              className="w-full resize-none rounded-xl border px-3 py-2 text-[12.5px] leading-relaxed outline-none focus:border-[var(--accent)]"
              style={{
                backgroundColor: 'var(--bg-canvas)',
                borderColor: 'var(--border-subtle)',
                color: 'var(--text-primary)',
              }}
            />
          </div>

          {err && (
            <div className="rounded-xl border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-xs text-rose-500">
              {err}
            </div>
          )}

          <div
            className="flex items-center justify-end gap-2 border-t pt-3.5"
            style={{ borderColor: 'var(--border-subtle)' }}
          >
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg px-3.5 py-1.5 text-[12.5px] transition-colors hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-secondary)' }}
            >
              取消
            </button>
            <button
              type="submit"
              disabled={busy || !selectedAgent}
              className="aio-btn-primary rounded-lg px-4 py-1.5 text-[12.5px] font-medium disabled:opacity-40"
            >
              {busy ? '拉入中…' : '确认拉入'}
            </button>
          </div>
        </form>
      </div>
    </div>
  )
}
