import { useState } from 'react'
import { ChevronRight, Plus, Trash2, UserRound, Users } from 'lucide-react'
import { readTemplates, saveTemplates, type TeamTemplate } from '../services/teamTemplates'
import { useAppStore } from '../stores/appStore'
import { getThemePreset } from '../theme/presets'
import { MemberListEditor } from './AgentModals'

export function TeamSettings({ endpoint }: { endpoint: string }) {
  const agents = useAppStore((s) => s.agents)
  const isDark = useAppStore((s) => getThemePreset(s.theme).isDark)
  const task = useAppStore((s) => s.tasks.find((t) => 'task:' + t.id === s.activeContextId))
  const runs = useAppStore((s) => s.runs).filter((r) => r.task_id === task?.id && r.status !== 'stopped')
  const [templates, setTemplates] = useState<TeamTemplate[] | null>(() => {
    try { return readTemplates(endpoint) } catch { return null }
  })
  const [draft, setDraft] = useState<TeamTemplate>()
  const [removing, setRemoving] = useState(false)
  const [error, setError] = useState('')
  const firstAgent = agents.find((a) => a.available)?.name

  if (!templates) return <p role="alert">无法读取本机模板，请检查浏览器存储。</p>

  function edit(template?: TeamTemplate) {
    setError('')
    setRemoving(false)
    setDraft(template)
  }

  function persist(next: TeamTemplate[]) {
    try {
      saveTemplates(endpoint, next)
      setTemplates(next)
      edit()
    } catch {
      setError('保存失败，请检查本机存储空间。')
    }
  }

  if (draft) {
    const name = draft.name.trim()
    const existing = templates.some((t) => t.id === draft.id)
    const duplicate = templates.some((t) => t.id !== draft.id && t.name === name)
    const unavailable = draft.members.find((m) => !agents.some((a) => a.available && a.name === m.agent))
    const save = () => {
      const next = { ...draft, name }
      persist(existing ? templates.map((t) => t.id === draft.id ? next : t) : [...templates, next])
    }
    return (
      <div className="space-y-4">
        <label className="settings-field">模板名称
          <input value={draft.name} placeholder="如 代码评审、前后端协作" maxLength={60}
            onChange={(e) => setDraft({ ...draft, name: e.target.value })} />
        </label>
        <MemberListEditor agents={agents} members={draft.members} isDark={isDark} editingTemplate
          onChange={(members) => setDraft({ ...draft, members })} />
        {duplicate && <p role="alert">这个模板名称已存在。</p>}
        {unavailable && <p role="alert">{unavailable.agent} 暂不可用，请更换成员。</p>}
        {error && <p role="alert">{error}</p>}
        <div className="settings-actions settings-team-footer">
          {removing ? (
            <>
              <span className="mr-auto">删除这个模板？</span>
              <button className="settings-button" onClick={() => setRemoving(false)}>取消</button>
              <button className="settings-button text-rose-500"
                onClick={() => persist(templates.filter((t) => t.id !== draft.id))}>确认删除</button>
            </>
          ) : (
            <>
              {existing && <button className="settings-icon mr-auto" aria-label="删除模板"
                onClick={() => setRemoving(true)}><Trash2 size={15} /></button>}
              <button className="settings-button" onClick={() => edit()}>取消</button>
              <button className="aio-btn-primary" onClick={save} disabled={!name || duplicate || Boolean(unavailable)}>保存模板</button>
            </>
          )}
        </div>
      </div>
    )
  }

  return (
    <>
      <div className="settings-actions">
        <h3 className="mr-auto font-medium">我的模板 · {templates.length}</h3>
        {runs.length > 0 && <button className="settings-button" onClick={() => edit({
          id: String(Date.now()), name: task?.title ?? '',
          members: runs.map((r, i) => ({
            key: 'member-' + i, agent: r.agent, role: r.role ?? '', roleDesc: r.role_desc ?? '',
            model: r.model, effort: r.effort, isLead: r.id === task?.lead_run_id,
          })),
        })}>从当前会话导入</button>}
        <button className="aio-btn-primary" disabled={!firstAgent} onClick={() => firstAgent && edit({
          id: String(Date.now()), name: '',
          members: [{ key: 'member-0', agent: firstAgent, role: '', roleDesc: '', isLead: false }],
        })}><Plus size={14} />新建模板</button>
      </div>
      {templates.length === 0 && (
        <div className="settings-empty">
          <Users size={28} strokeWidth={1.5} />
          <strong>保存常用的角色或团队</strong>
          <p>把成员、职责和模型存为模板，下次新建会话时直接选用。</p>
        </div>
      )}
      {templates.map((t) => {
        const Icon = t.members.length === 1 ? UserRound : Users
        return (
          <button key={t.id} className="settings-row" onClick={() => edit(t)}>
            <Icon size={18} className="text-[var(--accent)]" />
            <span className="min-w-0 flex-1">
              <span className="block truncate font-medium">{t.name}</span>
              <span className="settings-sub truncate">{t.members.map((m) => m.role || m.agent).join(' · ')}</span>
            </span>
            <ChevronRight size={15} />
          </button>
        )
      })}
      <p className="settings-note">模板仅保存在当前设备，不包含对话内容和权限。修改模板不会影响已有会话。</p>
    </>
  )
}
