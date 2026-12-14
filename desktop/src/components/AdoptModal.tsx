import { useId, useState } from 'react'
import { SelectField } from './SelectField'
import { GitMerge, X } from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import type { Run } from '../types'

interface AdoptModalProps {
  taskId: string
  taskTitle: string
  runs: Run[]
  onClose: () => void
}

export function AdoptModal({ taskId, taskTitle, runs, onClose }: AdoptModalProps) {
  const { client, refreshAll } = useAppStore()
  const fieldId = useId()
  const [winnerRunId, setWinnerRunId] = useState(runs[0]?.id ?? '')
  const [strategy, setStrategy] = useState<'squash' | 'merge' | 'rebase'>('squash')
  const [commitMsg, setCommitMsg] = useState(`feat: ${taskTitle}`)
  const [busy, setBusy] = useState(false)
  const [result, setResult] = useState<string | null>(null)
  const [err, setErr] = useState<string | null>(null)

  const handleAdopt = async () => {
    if (!client || !winnerRunId || busy) return
    setBusy(true)
    setErr(null)
    try {
      const res = await client.adoptTask(taskId, {
        winner_run_id: winnerRunId,
        strategy,
        commit_msg: commitMsg.trim() || undefined,
      })
      await refreshAll()
      setResult(`已通过 ${strategy} 将 ${res.merged_branch} 合并回 ${res.target_branch}`)
    } catch (ex) {
      setErr(ex instanceof Error ? ex.message : String(ex))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/65 p-4 backdrop-blur-xs">
      <div
        className="w-full max-w-md rounded-xl border p-5 shadow-2xl"
        style={{ backgroundColor: 'var(--bg-panel)', borderColor: 'var(--border-subtle)' }}
      >
        <div className="mb-4 flex items-center justify-between">
          <div className="flex items-center gap-2 text-sm font-semibold">
            <GitMerge className="h-4 w-4 text-emerald-400" />
            合并任务变更（Adopt）
          </div>
          <button type="button" onClick={onClose} className="rounded p-1 hover:bg-white/10">
            <X className="h-4 w-4" />
          </button>
        </div>

        <div className="space-y-3 text-xs">
          <div>
            <label htmlFor={fieldId} className="mb-1 block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              选择采纳的 Run 分支
            </label>
            <SelectField
              id={fieldId}
              label="选择采纳的 Run 分支"
              value={winnerRunId}
              options={runs.map((r) => ({ value: r.id, label: r.agent, detail: r.branch || r.worktree_path }))}
              onChange={setWinnerRunId}
            />
          </div>

          <div>
            <label className="mb-1 block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              合并策略
            </label>
            <div className="grid grid-cols-3 gap-1.5">
              {(['squash', 'merge', 'rebase'] as const).map((s) => (
                <button
                  key={s}
                  type="button"
                  onClick={() => setStrategy(s)}
                  className="rounded-lg border py-1.5 font-medium capitalize"
                  style={{
                    borderColor: strategy === s ? 'var(--border-active)' : 'var(--border-subtle)',
                    color: strategy === s ? '#38bdf8' : 'var(--text-secondary)',
                  }}
                >
                  {s}
                </button>
              ))}
            </div>
          </div>

          <div>
            <label className="mb-1 block text-[11px]" style={{ color: 'var(--text-secondary)' }}>
              提交信息（Squash / Merge）
            </label>
            <input
              value={commitMsg}
              onChange={(e) => setCommitMsg(e.target.value)}
              className="w-full rounded-lg border px-3 py-2 text-xs outline-none focus:border-sky-500"
              style={{ backgroundColor: 'var(--bg-canvas)', borderColor: 'var(--border-subtle)' }}
            />
          </div>

          {result && (
            <div className="rounded-lg border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-emerald-300">
              {result}
            </div>
          )}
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
              关闭
            </button>
            {!result && (
              <button
                type="button"
                disabled={busy || !winnerRunId}
                onClick={() => void handleAdopt()}
                className="rounded-lg bg-emerald-500 px-4 py-1.5 font-semibold text-slate-950 hover:bg-emerald-400 disabled:opacity-40"
              >
                {busy ? '合并中…' : '确认合并回主分支'}
              </button>
            )}
          </div>
        </div>
      </div>
    </div>
  )
}
