import { useEffect, useState } from 'react'
import { FileText, FolderGit2, Loader2, Plus, Star, Trash2, Users } from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import type { Project, ProjectMember, ProjectStandardsResponse } from '../types'
import { ROLE_PRESETS } from '../utils/format'
import { AgentBrandIcon } from './AgentAvatar'
import {
  Badge,
  Button,
  EmptyState,
  FieldLabel,
  Modal,
  SegmentedControl,
  SelectField,
  TextArea,
  TextInput,
} from './ui'

const PERM_OPTIONS: Array<{ value: string; label: string }> = [
  { value: 'default', label: 'DEF' },
  { value: 'auto', label: 'AUTO' },
  { value: 'yolo', label: 'YOLO' },
  { value: 'plan', label: 'PLAN' },
]

const WORK_MODE_OPTIONS = [
  { value: 'shared', label: '共享 Worktree' },
  { value: 'isolated', label: '成员独立分支' },
  { value: 'local', label: '直连目录' },
]

export function ProjectTeamModal({
  project,
  onClose,
}: {
  project: Project
  onClose: () => void
}) {
  const client = useAppStore((s) => s.client)
  const agents = useAppStore((s) => s.agents)
  const refreshAll = useAppStore((s) => s.refreshAll)

  const availableAgents = agents.filter((a) => a.available)
  const fallbackAgent = availableAgents[0]?.name ?? agents[0]?.name ?? 'codex'

  const [name, setName] = useState(project.name)
  const [description, setDescription] = useState(project.description ?? '')
  const [defaultWorkMode, setDefaultWorkMode] = useState(project.default_work_mode || 'shared')
  const [standardsNote, setStandardsNote] = useState(project.standards_note ?? '')
  const [standardsFilesInput, setStandardsFilesInput] = useState((project.standards_files ?? []).join(', '))
  const [standardsInfo, setStandardsInfo] = useState<ProjectStandardsResponse | null>(null)
  const [loadingStandards, setLoadingStandards] = useState(false)
  const [team, setTeam] = useState<ProjectMember[]>(() =>
    project.team && project.team.length > 0
      ? project.team.map((m, idx) => ({ ...m, id: m.id || `pm-${idx}` }))
      : [
          {
            id: 'pm-0',
            agent: fallbackAgent,
            role: 'backend',
            role_desc: '主力开发与实现',
            perm_mode: 'yolo',
            is_lead: true,
          },
        ],
  )
  const [saving, setSaving] = useState(false)
  const [err, setErr] = useState('')

  useEffect(() => {
    if (!client) return
    let cancelled = false
    setLoadingStandards(true)
    void client
      .getProjectStandards(project.id)
      .then((res) => {
        if (!cancelled) setStandardsInfo(res)
      })
      .catch(() => {
        if (!cancelled) setStandardsInfo(null)
      })
      .finally(() => {
        if (!cancelled) setLoadingStandards(false)
      })
    return () => {
      cancelled = true
    }
  }, [client, project.id])

  const addMember = () => {
    const used = new Set(team.map((m) => m.agent))
    const nextAgent = availableAgents.find((a) => !used.has(a.name))?.name ?? fallbackAgent
    setTeam((prev) => [
      ...prev,
      {
        id: `pm-${Date.now()}-${prev.length}`,
        agent: nextAgent,
        role: prev.length === 1 ? 'qa' : '',
        role_desc: prev.length === 1 ? '代码评审与测试验证' : '',
        perm_mode: 'yolo',
        is_lead: prev.length === 0,
      },
    ])
  }

  const updateMember = (idx: number, patch: Partial<ProjectMember>) => {
    setTeam((prev) =>
      prev.map((m, i) => {
        if (i === idx) return { ...m, ...patch }
        if (patch.is_lead) return { ...m, is_lead: false }
        return m
      }),
    )
  }

  const removeMember = (idx: number) => {
    setTeam((prev) => prev.filter((_, i) => i !== idx))
  }

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault()
    if (!client || saving) return
    setSaving(true)
    setErr('')
    try {
      const parsedFiles = standardsFilesInput
        .split(/[\n,]+/)
        .map((s) => s.trim())
        .filter(Boolean)
      await client.updateProject(project.id, {
        name: name.trim() || project.name,
        description: description.trim(),
        default_work_mode: defaultWorkMode,
        team,
        standards_note: standardsNote.trim(),
        standards_files: parsedFiles,
      })
      await refreshAll()
      onClose()
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setSaving(false)
    }
  }

  const agentOptions = (fallback: string) =>
    (agents.length ? agents : [{ name: fallback, label: fallback, available: true }]).map((a) => ({
      value: a.name,
      label: a.label,
      detail: a.available ? undefined : '未安装',
    }))

  return (
    <Modal
      title={`项目配置、规范与固定团队 · ${project.name}`}
      icon={<FolderGit2 className="h-4 w-4 shrink-0 text-[var(--accent)]" aria-hidden="true" />}
      onClose={onClose}
      maxWidthClass="max-w-[660px]"
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button variant="primary" type="submit" form="project-team-form" loading={saving}>
            保存项目配置
          </Button>
        </>
      }
    >
      <form id="project-team-form" onSubmit={(e) => void handleSave(e)} className="space-y-4 p-5 text-xs">
        <div className="grid gap-3 sm:grid-cols-2">
          <div>
            <FieldLabel htmlFor="proj-name-input">项目名称</FieldLabel>
            <TextInput
              id="proj-name-input"
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </div>
          <div>
            <FieldLabel>默认工作空间模式</FieldLabel>
            <SegmentedControl
              options={WORK_MODE_OPTIONS}
              value={defaultWorkMode}
              onChange={setDefaultWorkMode}
            />
          </div>
        </div>

        <div>
          <FieldLabel htmlFor="proj-desc-input">项目简介 / 技术栈摘要</FieldLabel>
          <TextInput
            id="proj-desc-input"
            value={description}
            onChange={(e) => setDescription(e.target.value)}
            placeholder="例如：Go Daemon + React Web 多 Agent 协作工作空间"
          />
        </div>

        {/* Auto-discovered + custom project standards */}
        <section
          className="space-y-2.5 rounded-xl border p-3.5"
          style={{ backgroundColor: 'var(--bg-surface)', borderColor: 'var(--border-subtle)' }}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5 text-[12px] font-semibold text-[var(--text-primary)]">
              <FileText className="h-3.5 w-3.5 text-[var(--accent)]" aria-hidden="true" />
              <span>项目规范（自动发现并同步注入全部成员）</span>
            </div>
            <Badge tone={standardsInfo && standardsInfo.sources.length > 0 ? 'success' : 'neutral'}>
              {loadingStandards
                ? '扫描中…'
                : `${standardsInfo?.sources.length ?? 0} 份仓库规范已生效`}
            </Badge>
          </div>

          <p className="text-[11px] text-[var(--text-muted)]">
            AIO 自动扫描仓库内的 <code className="font-mono">AGENTS.md</code>、<code className="font-mono">CLAUDE.md</code>、
            <code className="font-mono">docs/UI-SYSTEM.md</code> 等规范文件；内容更新后，下一轮对话会自动重新同步给所有 Agent（未变更时不重复消耗 Token）。
          </p>

          {loadingStandards ? (
            <div className="flex items-center gap-1.5 py-1 text-[11.5px] text-[var(--text-muted)]">
              <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" />
              正在检查仓库规范文件…
            </div>
          ) : standardsInfo && standardsInfo.sources.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {standardsInfo.sources.map((src) => (
                <Badge key={src.rel_path} tone={src.source === 'custom' ? 'accent' : 'neutral'} title={src.abs_path}>
                  <span className="font-mono">{src.rel_path}</span>
                  <span>· {src.source === 'custom' ? '自定义' : '自动发现'}</span>
                </Badge>
              ))}
            </div>
          ) : (
            <div className="text-[11px] text-[var(--text-muted)]">
              暂未发现仓库内置规范文件，可在仓库根目录创建 <code className="font-mono">AGENTS.md</code> 或下方补充。
            </div>
          )}

          <div className="grid gap-2.5 pt-1">
            <div>
              <FieldLabel htmlFor="proj-standards-note">项目补充规范 / UI 设计红线（直接注入）</FieldLabel>
              <TextArea
                id="proj-standards-note"
                rows={2}
                compact
                value={standardsNote}
                onChange={(e) => setStandardsNote(e.target.value)}
                placeholder="例如：所有前端组件统一复用 components/ui 原语与 index.css 变量，禁止新增原生下拉框或硬编码颜色。"
              />
            </div>
            <div>
              <FieldLabel htmlFor="proj-standards-files">额外关联的仓库规范文件（相对路径，逗号分隔）</FieldLabel>
              <TextInput
                id="proj-standards-files"
                compact
                value={standardsFilesInput}
                onChange={(e) => setStandardsFilesInput(e.target.value)}
                placeholder="例如：docs/UI-SYSTEM.md, docs/API-CONTRACT.md"
              />
            </div>
          </div>
        </section>

        {/* Fixed Team */}
        <section className="space-y-2.5">
          <div className="flex items-center justify-between">
            <div className="flex items-center gap-1.5 text-[12px] font-semibold text-[var(--text-primary)]">
              <Users className="h-3.5 w-3.5 text-[var(--accent)]" aria-hidden="true" />
              <span>项目固定团队（新开话题自动继承，无需重复配置）</span>
            </div>
            <Button variant="ghost" size="xs" onClick={addMember} icon={<Plus className="h-3.5 w-3.5" />}>
              添加成员
            </Button>
          </div>

          {team.length === 0 ? (
            <EmptyState>暂未配置固定团队成员，点击右上角添加</EmptyState>
          ) : (
            <div className="space-y-2">
              {team.map((m, idx) => (
                <div
                  key={m.id || idx}
                  className="space-y-2 rounded-xl border p-3"
                  style={{
                    backgroundColor: 'var(--bg-surface)',
                    borderColor: m.is_lead ? 'var(--accent)' : 'var(--border-subtle)',
                  }}
                >
                  <div className="flex flex-wrap items-center gap-2">
                    <div className="flex items-center gap-1.5">
                      <AgentBrandIcon agent={m.agent} className="h-4 w-4 shrink-0" />
                      <div className="w-[132px]">
                        <SelectField
                          label="底层 Agent"
                          compact
                          value={m.agent}
                          options={agentOptions(m.agent)}
                          onChange={(val) => updateMember(idx, { agent: val })}
                          className="w-full max-w-none"
                        />
                      </div>
                    </div>

                    <TextInput
                      compact
                      value={m.role ?? ''}
                      onChange={(e) => updateMember(idx, { role: e.target.value })}
                      placeholder="角色（如 backend / frontend / qa）"
                      list="aio-role-presets"
                      className="min-w-[110px] flex-1"
                    />

                    <div
                      className="flex items-center gap-0.5 rounded-lg border p-0.5"
                      style={{ borderColor: 'var(--border-subtle)' }}
                    >
                      {PERM_OPTIONS.map((p) => (
                        <button
                          key={p.value}
                          type="button"
                          onClick={() => updateMember(idx, { perm_mode: p.value })}
                          className="rounded px-1.5 py-0.5 text-[10.5px] font-medium transition-colors"
                          style={{
                            backgroundColor:
                              (m.perm_mode || 'default') === p.value ? 'var(--accent-soft)' : 'transparent',
                            color:
                              (m.perm_mode || 'default') === p.value
                                ? 'var(--accent)'
                                : 'var(--text-muted)',
                          }}
                        >
                          {p.label}
                        </button>
                      ))}
                    </div>

                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => updateMember(idx, { is_lead: !m.is_lead })}
                      title={m.is_lead ? '当前默认主责（新话题默认发给他）' : '设为项目默认主责'}
                      style={{ color: m.is_lead ? 'var(--accent)' : 'var(--text-muted)' }}
                      icon={<Star className={`h-3.5 w-3.5 ${m.is_lead ? 'fill-current' : ''}`} />}
                    >
                      主责
                    </Button>

                    <Button
                      variant="ghost"
                      size="xs"
                      aria-label="移除成员"
                      title="移除成员"
                      onClick={() => removeMember(idx)}
                      className="text-rose-500 hover:bg-rose-500/10"
                      icon={<Trash2 className="h-3.5 w-3.5" />}
                    />
                  </div>

                  <TextInput
                    compact
                    value={m.role_desc ?? ''}
                    onChange={(e) => updateMember(idx, { role_desc: e.target.value })}
                    placeholder="职责分工说明（例如：负责 Go 后端架构、协议与测试）"
                    className="text-[11.5px] text-[var(--text-secondary)]"
                  />
                </div>
              ))}
              <datalist id="aio-role-presets">
                {ROLE_PRESETS.map((r) => (
                  <option key={r.role} value={r.role}>
                    {r.desc}
                  </option>
                ))}
              </datalist>
            </div>
          )}
        </section>

        {err && (
          <div className="rounded-lg bg-rose-500/10 px-3 py-2 text-[11.5px] text-rose-500">{err}</div>
        )}
      </form>
    </Modal>
  )
}
