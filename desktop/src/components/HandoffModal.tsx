import { useEffect, useId, useState } from 'react'
import { SelectField } from './SelectField'
import { ArrowRightLeft, Send, X } from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import type { Run } from '../types'

interface HandoffModalProps {
  sourceRun: Run
  siblingRuns: Run[]
  onClose: () => void
}

export function HandoffModal({ sourceRun, siblingRuns, onClose }: HandoffModalProps) {
  const { client, agents, refreshAll, selectRunForTask } = useAppStore()
  const [presets, setPresets] = useState<{ id: string; label: string; description: string }[]>([
    { id: 'continue', label: '无缝接力继续', description: '收集当前 Diff/日志与终端上下文继续完成' },
    { id: 'review', label: '交叉代码审阅', description: '请另一个 Agent 审查当前所有改动并指出隐患' },
    { id: 'fix', label: '排错与修复', description: '根据当前报错与变更定位根因并修复' },
  ])
  const [presetId, setPresetId] = useState('continue')
  const [targetMode, setTargetMode] = useState<'existing' | 'new'>(
    siblingRuns.length > 0 ? 'existing' : 'new',
  )
  const fieldId = useId()
  const [targetRunId, setTargetRunId] = useState(siblingRuns[0]?.id ?? '')
  const availableAgents = agents.filter((a) => a.available)
  const defaultNewAgent =
    availableAgents.find((a) => a.name !== sourceRun.agent)?.name ??
    availableAgents[0]?.name ??
    'claude'
  const [targetAgent, setTargetAgent] = useState(defaultNewAgent)
  const [note, setNote] = useState('')
  const [brief, setBrief] = useState('')
  const [loading, setLoading] = useState(false)
  const [sending, setSending] = useState(false)
  const [err, setErr] = useState<string | null>(null)

  useEffect(() => {
    if (!client) return
    void client.handoffPresets().then((list) => {
      if (list.length > 0) setPresets(list)
    }).catch(() => {})
  }, [client])

  useEffect(() => {
    if (!client) return
    setLoading(true)
    const targetName =
      targetMode === 'existing'
        ? siblingRuns.find((r) => r.id === targetRunId)?.agent ?? targetAgent
        : targetAgent
    void client
      .handoffPreview({
        source_run_id: sourceRun.id,
        target_agent: targetName,
        preset_id: presetId,
        custom_note: note,
      })
      .then((res) => setBrief(res.brief))
      .catch((ex) => setErr(ex instanceof Error ? ex.message : String(ex)))
      .finally(() => setLoading(false))
  }, [client, sourceRun.id, presetId, note, targetMode, targetRunId, targetAgent, siblingRuns])

  const handleSend = async () => {
    if (!client || sending) return
    setSending(true)
    setErr(null)
    try {
      if (targetMode === 'existing' && targetRunId) {
        await client.handoffSend({
          source_run_id: sourceRun.id,
          target_run_id: targetRunId,
          target_agent: siblingRuns.find((r) => r.id === targetRunId)?.agent ?? targetAgent,
          preset_id: presetId,
          brief,
        })
        selectRunForTask(sourceRun.task_id, targetRunId)
      } else {
        const res = await client.addTaskRuns(sourceRun.task_id, {
          agents: [targetAgent],
          prompt: brief,
        })
        await refreshAll()
        if (res?.runs?.[0]?.id) {
          selectRunForTask(sourceRun.task_id, res.runs[0].id)
        }
      }
      onClose()
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setSending(false)
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4 backdrop-blur-xs">
      <div
        className="flex w-full max-w-2xl flex-col rounded-xl border p-5 shadow-2xl"
        style={{ backgroundColor: 'var(--bg-panel)', borderColor: 'var(--border-subtle)' }}
      >
        <div className="mb-4 flex items-center justify-between">
          <div className="flex items-center gap-2 text-sm font-semibold">
            <ArrowRightLeft className="h-4 w-4 text-sky-400" />
            跨 Agent 上下文交接（从 {sourceRun.agent}）
          </div>
          <button type="button" onClick={onClose} className="rounded p-1 hover:bg-white/10">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-3 text-xs">
          {/* Preset Picker */}
          <div className="grid grid-cols-3 gap-2">
            {presets.map((p) => (
              <button
                key={p.id}
                type="button"
                onClick={() => setPresetId(p.id)}
                className="rounded-lg border p-2 text-left transition"
                style={{
                  backgroundColor: presetId === p.id ? 'rgba(56,189,248,0.12)' : 'var(--bg-canvas)',
                  borderColor: presetId === p.id ? 'var(--border-active)' : 'var(--border-subtle)',
                }}
              >
                <div className="font-semibold">{p.label}</div>
                <div className="mt-0.5 text-[10px]" style={{ color: 'var(--text-muted)' }}>
                  {p.description}
                </div>
              </button>
            ))}
          </div>

          {/* Target Selection */}
          <div className="grid grid-cols-2 gap-3">
            <div>
              <label className="mb-1 block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                交接目标方式
              </label>
              <div className="flex gap-1.5">
                {siblingRuns.length > 0 && (
                  <button
                    type="button"
                    onClick={() => setTargetMode('existing')}
                    className="flex-1 rounded-lg border py-1.5 text-xs font-medium"
                    style={{
                      borderColor: targetMode === 'existing' ? 'var(--border-active)' : 'var(--border-subtle)',
                      color: targetMode === 'existing' ? '#38bdf8' : 'var(--text-secondary)',
                    }}
                  >
                    注入已有 Run
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => setTargetMode('new')}
                  className="flex-1 rounded-lg border py-1.5 text-xs font-medium"
                  style={{
                    borderColor: targetMode === 'new' ? 'var(--border-active)' : 'var(--border-subtle)',
                    color: targetMode === 'new' ? '#38bdf8' : 'var(--text-secondary)',
                  }}
                >
                  新起一个 Agent
                </button>
              </div>
            </div>

            <div>
              <label htmlFor={fieldId} className="mb-1 block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
                目标 Agent
              </label>
              {targetMode === 'existing' && siblingRuns.length > 0 ? (
                <SelectField
                  id={fieldId}
                  label="目标 Agent"
                  value={targetRunId}
                  onChange={setTargetRunId}
                  options={siblingRuns.map((r) => ({ value: r.id, label: `${r.agent} (${r.status})` }))}
                />
              ) : (
                <SelectField
                  id={fieldId}
                  label="目标 Agent"
                  value={targetAgent}
                  onChange={setTargetAgent}
                  options={availableAgents.map((a) => ({ value: a.name, label: a.label }))}
                />
              )}
            </div>
          </div>

          <input
            value={note}
            onChange={(e) => setNote(e.target.value)}
            placeholder="补充给接手 Agent 的额外说明（可选）…"
            className="w-full rounded-lg border px-3 py-1.5 text-xs outline-none focus:border-sky-500"
            style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
          />

          <div>
            <div className="mb-1 flex items-center justify-between text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              <span>交接上下文摘要（可直接编辑）</span>
              {loading && <span className="text-sky-400">正在收集 Git Diff 与屏幕状态…</span>}
            </div>
            <textarea
              rows={9}
              value={brief}
              onChange={(e) => setBrief(e.target.value)}
              className="w-full rounded-lg border p-2.5 font-mono text-[11px] outline-none focus:border-sky-500"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            />
          </div>

          {err && (
            <div className="rounded-lg border border-rose-500/30 bg-rose-500/10 px-3 py-2 text-rose-300">
              {err}
            </div>
          )}

          <div className="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onClose}
              className="rounded-lg border px-3.5 py-1.5"
              style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
            >
              取消
            </button>
            <button
              type="button"
              disabled={sending || !brief.trim()}
              onClick={() => void handleSend()}
              className="flex items-center gap-1.5 rounded-lg bg-sky-500 px-4 py-1.5 font-semibold text-slate-950 hover:bg-sky-400 disabled:opacity-40"
            >
              <Send className="h-3.5 w-3.5" />
              {sending ? '交接中…' : '确认交接'}
            </button>
          </div>
        </div>
      </div>
    </div>
  )
}
