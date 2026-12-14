import { useState } from 'react'
import { SelectField } from '../components/SelectField'
import { useAppStore } from '../stores/appStore'
import {
  emptyProfile,
  kinds,
  policies,
  progress,
  selectOptions,
  states,
  type Board,
  type Change,
  type Entry,
  type Mutate,
  type Profile,
} from './model'

export function State({ value }: { value: string }) {
  return (
    <span className="wb-state" data-state={value}>
      {progress[value] ?? value}
    </span>
  )
}

export function Projects({
  value,
  change,
  exclude,
}: {
  value: string[]
  change: (ids: string[]) => void
  exclude?: string
}) {
  const projects = useAppStore((s) => s.projects)
  return (
    <div className="wb-row">
      {projects.length === 0 && <small>暂无项目，可通过侧栏新建项目会话</small>}
      {projects
        .filter((p) => p.id !== exclude)
        .map((p) => (
          <label className="wb-check" key={p.id} title={p.repo_path}>
            <input
              type="checkbox"
              checked={value.includes(p.id)}
              onChange={(e) => change(e.target.checked ? [...value, p.id] : value.filter((id) => id !== p.id))}
            />
            {p.name}
          </label>
        ))}
    </div>
  )
}

interface HistoryProps {
  history: Change[]
  open: (task: string) => void
}

export function HistoryList({ history, open }: HistoryProps) {
  const tasks = useAppStore((s) => s.tasks)
  return (
    <ol className="wb-history">
      {history.slice().reverse().map(({ at, task, text }, index) => (
        <li key={at + index}>
          <time dateTime={at}>{new Date(at).toLocaleString()}</time>
          {task && tasks.some((t) => t.id === task) && (
            <button type="button" onClick={() => open(task)}>打开来源会话 ↗</button>
          )}
          <p>{text}</p>
        </li>
      ))}
    </ol>
  )
}

export function History({ history, open }: HistoryProps) {
  return (
    <details>
      <summary>记录与来源 · {history.length}</summary>
      <HistoryList history={history} open={open} />
    </details>
  )
}

export function EntryEditor({
  initial,
  entries,
  save,
  cancel,
  open,
}: {
  initial: Entry
  entries: Entry[]
  save: Mutate
  cancel: () => void
  open: (task: string) => void
}) {
  const [e, set] = useState(initial)
  const [note, setNote] = useState('')
  const update = (fields: Partial<Entry>) => set({ ...e, ...fields })
  return (
    <form
      className="wb-form wb-card"
      onSubmit={(ev) => {
        ev.preventDefault()
        void save(
          { action: 'entry', entry: { ...e, history: [] }, text: note || (e.id ? '编辑记录' : '新建记录') },
          cancel,
        )
      }}
    >
      <label>
        标题
        <input
          autoFocus
          required
          maxLength={180}
          value={e.title}
          onChange={(ev) => update({ title: ev.target.value })}
        />
      </label>
      <div className="wb-grid">
        <label>
          类型
          <SelectField label="类型" value={e.kind} options={selectOptions(kinds)} onChange={(kind) => update({ kind })} />
        </label>
        <label>
          状态
          <SelectField label="状态" value={e.status} options={selectOptions(states)} onChange={(status) => update({ status })} />
        </label>
        <label>
          优先级
          <SelectField
            label="优先级"
            value={e.priority}
            options={selectOptions({ '': '待评估', P0: 'P0', P1: 'P1', P2: 'P2', P3: 'P3' })}
            onChange={(priority) => update({ priority })}
          />
        </label>
        <label>
          目标版本
          <input
            value={e.version}
            placeholder="未排期"
            onChange={(ev) => update({ version: ev.target.value })}
          />
        </label>
      </div>
      <label>
        背景、范围与验收标准
        <textarea rows={5} value={e.detail} onChange={(ev) => update({ detail: ev.target.value })} />
      </label>
      <div>
        关联项目 · 不选则放入全局待整理区
        <Projects value={e.projects ?? []} change={(projects) => update({ projects })} />
      </div>
      {entries.length > 1 && (
        <details>
          <summary>关联记录 · {e.links?.length ?? 0}</summary>
          {entries
            .filter((x) => x.id !== e.id)
            .map((x) => (
              <label key={x.id} className="wb-check">
                <input
                  type="checkbox"
                  checked={e.links?.includes(x.id) ?? false}
                  onChange={(ev) =>
                    update({
                      links: ev.target.checked
                        ? [...(e.links ?? []), x.id]
                        : e.links?.filter((id) => id !== x.id),
                    })
                  }
                />
                {x.title}
              </label>
            ))}
        </details>
      )}
      {e.id && (
        <>
          <label>
            补充反馈或变更原因
            <input value={note} onChange={(ev) => setNote(ev.target.value)} />
          </label>
          <History history={e.history} open={open} />
        </>
      )}
      <div className="wb-row">
        <button className="wb-main" type="submit">
          保存
        </button>
        <button type="button" onClick={cancel}>
          取消
        </button>
        {e.id && e.status !== 'discarded' && (
          <button
            type="button"
            onClick={() =>
              void save(
                { action: 'entry', entry: { ...e, history: [], status: 'discarded' }, text: '撤销收集' },
                cancel,
              )
            }
          >
            撤销收集
          </button>
        )}
      </div>
    </form>
  )
}

export function Settings({ scope, board, save }: { scope: string; board: Board; save: Mutate }) {
  const [p, set] = useState(board.profiles[scope] ?? emptyProfile)
  const [saved, setSaved] = useState(false)
  const update = (fields: Partial<Profile>) => {
    setSaved(false)
    set({ ...p, ...fields })
  }
  return (
    <form
      className="wb-form wb-card"
      onSubmit={(e) => {
        e.preventDefault()
        void save({ action: 'profile', id: scope, profile: p }, () => setSaved(true))
      }}
    >
      <label>
        默认交付策略
        <SelectField
          label="默认交付策略"
          value={p.policy}
          options={selectOptions({ '': scope === 'global' ? '系统默认 · 验证后推送' : '沿用上级设置', ...policies })}
          onChange={(policy) => update({ policy })}
        />
      </label>
      <small>本次指令优先，其次是工作项、会话、项目及全局配置。已创建的工作项保持原策略。</small>
      {scope.startsWith('project/') && (
        <>
          <label>
            项目助手
            <SelectField
              label="项目助手"
              value={p.agent}
              options={selectOptions({ '': '默认 · Codex', codex: 'Codex', agy: 'Agy', claude: 'Claude' })}
              onChange={(agent) => update({ agent })}
            />
          </label>
          <label>
            交付前验证命令
            <input
              placeholder="go test ./..."
              value={p.check}
              onChange={(e) => update({ check: e.target.value })}
            />
          </label>
          <label>
            本地预览命令
            <input
              placeholder="pnpm dev --host 127.0.0.1 --port {port}"
              value={p.start}
              onChange={(e) => update({ start: e.target.value })}
            />
          </label>
          <small>
            仅填写可信命令。使用 sh 在工作区根目录执行，预览自动分配端口。未指定验证命令时暂停提交。
          </small>
          <div>
            本项目依赖的项目
            <Projects
              value={p.depends ?? []}
              exclude={scope.slice(8)}
              change={(depends) => update({ depends })}
            />
          </div>
        </>
      )}
      <div className="wb-row">
        <button className="wb-main">保存设置</button>
        {saved && <span role="status">已保存</span>}
      </div>
    </form>
  )
}
