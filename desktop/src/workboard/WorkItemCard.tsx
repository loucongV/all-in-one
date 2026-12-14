import { useId, useState } from 'react'
import { Menu, MenuButton, MenuItem, MenuItems, MenuSeparator } from '@headlessui/react'
import {
  Archive, ArrowUpRight, Check, ChevronDown, ExternalLink, FileCode2, FileText,
  Folder, GitBranch, History, MoreHorizontal, Play, RotateCw, Square, Terminal, X,
} from 'lucide-react'
import { SelectField } from '../components/SelectField'
import { HistoryList, State } from './Controls'
import { policies, selectOptions, workflows, type Item, type Mutate } from './model'

const logs = { diff: '验证版本差异', check: '验证日志', log: '预览日志' }
type Log = keyof typeof logs
type Panel = { kind: 'result' | 'history' } | { kind: Log; text: string }

interface WorkItemCardProps {
  item: Item
  project: string
  hasTask: boolean
  service?: string
  open: (task: string) => void
  save: Mutate
  view: (id: string, kind: Log, show: (text: string) => void) => void
}

const updatedAt = new Intl.DateTimeFormat('zh-CN', {
  month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false,
})

export function WorkItemCard({ item, project, hasTask, service, open, save, view }: WorkItemCardProps) {
  const [panel, setPanel] = useState<Panel>()
  const panelId = useId()
  const { id, status, repos } = item
  const canManage = ['building', 'blocked', 'local', 'acceptance'].includes(status)
  const managed = Boolean(repos?.length)
  const changed = repos?.some((repo) => repo.files?.length)
  const updated = Date.parse(item.updated)
  const needsAttention = status === 'blocked' || status === 'acceptance'
  const toggle = (kind: 'result' | 'history') => setPanel(panel?.kind === kind ? undefined : { kind })
  const showLog = (kind: Log) => view(id, kind, (text) => setPanel({ kind, text }))

  return (
    <article className="wb-item" aria-labelledby={panelId + '-title'}>
      <div className="wb-item-head">
        <State value={status} />
        <span className="wb-project" title={project}>
          <Folder size={14} /><span className="truncate">{project}</span>
        </span>
        {Number.isFinite(updated) && (
          <time dateTime={item.updated} title={new Date(updated).toLocaleString()}>{updatedAt.format(updated)}</time>
        )}
        <Menu>
          <MenuButton type="button" className="wb-icon" aria-label="更多工作项操作" title="更多操作">
            <MoreHorizontal size={17} />
          </MenuButton>
          <MenuItems
            anchor={{ to: 'bottom end', gap: 5, padding: 8 }}
            modal={false}
            className="aio-menu-surface aio-select-menu wb-item-menu"
          >
            {managed && status !== 'building' && (
              <MenuItem as="button" type="button" className="aio-select-option" onClick={() => showLog('check')}>
                <FileText size={14} />验证日志
              </MenuItem>
            )}
            <MenuItem as="button" type="button" className="aio-select-option" onClick={() => showLog('log')}>
              <Terminal size={14} />预览日志
            </MenuItem>
            {managed && canManage && status !== 'blocked' && (
              <MenuItem as="button" type="button" className="aio-select-option" onClick={() => void save({ action: 'check', id })}>
                <RotateCw size={14} />重新检查
              </MenuItem>
            )}
            {canManage && (
              <>
                <MenuSeparator className="my-1 h-px bg-[var(--border-subtle)]" />
                <MenuItem as="button" type="button" className="aio-select-option" onClick={() => void save({ action: 'close', id })}>
                  <Archive size={14} />结束跟踪并保留文件
                </MenuItem>
              </>
            )}
          </MenuItems>
        </Menu>
      </div>

      <h3 id={panelId + '-title'}>{item.title}</h3>
      <div className="wb-meta">
        <span>{workflows[item.workflow] ?? item.workflow}</span>
        {managed && canManage ? (
          <SelectField
            compact
            label="更改本项策略"
            value={item.policy}
            options={selectOptions(policies)}
            onChange={(policy) => {
              if (policy !== item.policy) void save({ action: 'policy', id, policy })
            }}
          />
        ) : (
          status !== 'local' && <span>{policies[item.policy]}</span>
        )}
        <code className="truncate" title={item.root}>{item.root}</code>
      </div>

      {needsAttention && item.result && <p className="wb-notice">{item.result}</p>}
      <div className="wb-item-footer">
        <div className="wb-item-links">
          <button type="button" aria-expanded={panel?.kind === 'result'} aria-controls={panelId} onClick={() => toggle('result')}>
            <ChevronDown size={14} className={panel?.kind === 'result' ? 'rotate-180' : ''} />详情
          </button>
          {!!item.history?.length && (
            <button type="button" aria-expanded={panel?.kind === 'history'} aria-controls={panelId} onClick={() => toggle('history')}>
              <History size={14} />记录与来源 <span>{item.history.length}</span>
            </button>
          )}
          {changed && (
            <button type="button" onClick={() => showLog('diff')} title="验证版本差异">
              <FileCode2 size={14} />查看差异
            </button>
          )}
        </div>
        <div className="wb-item-actions">
          {service ? (
            <>
              <a href={service} target="_blank" rel="noreferrer" title={service}>
                打开预览 <ExternalLink size={13} />
              </a>
              <button type="button" onClick={() => void save({ action: 'stop', id })}>
                <Square size={12} />停止服务
              </button>
            </>
          ) : (
            <button type="button" onClick={() => void save({ action: 'start', id })}>
              <Play size={13} />启动预览
            </button>
          )}
          {hasTask && (
            <button type="button" className="wb-return" onClick={() => open(item.task)}>
              返回会话 <ArrowUpRight size={14} />
            </button>
          )}
          {managed && status === 'blocked' && (
            <button type="button" className="wb-main" onClick={() => void save({ action: 'check', id })}>
              <RotateCw size={14} />重新检查
            </button>
          )}
          {status === 'acceptance' && (
            <button type="button" className="wb-main" onClick={() => void save({ action: 'approve', id, text: item.message })}>
              <Check size={14} />验收通过并推送
            </button>
          )}
        </div>
      </div>

      <div className="wb-item-panel" id={panelId} hidden={!panel}>
        {panel?.kind === 'result' && (
          <>
            <dl>
              <dt>工作区</dt><dd>{item.root}</dd>
              <dt>交付策略</dt><dd>{policies[item.policy] ?? item.policy}</dd>
            </dl>
            {!needsAttention && item.result && <p>{item.result}</p>}
            {repos?.map((repo) => (
              <details key={repo.path}>
                <summary>
                  <GitBranch size={13} className="inline" /> {repo.branch} · {repo.files?.length ?? 0} 个文件{' '}
                  {repo.commit?.slice(0, 8)} {repo.pushed ? '已推送' : ''}
                </summary>
                <code>{repo.path}</code>
                <p>{repo.files?.join('\n')}</p>
              </details>
            ))}
          </>
        )}
        {panel?.kind === 'history' && <HistoryList history={item.history} open={open} />}
        {panel && 'text' in panel && (
          <>
            <div className="wb-row justify-between">
              <strong>{logs[panel.kind]}</strong>
              <button type="button" className="wb-icon" aria-label="收起日志或差异" onClick={() => setPanel(undefined)}>
                <X size={15} />
              </button>
            </div>
            <pre>{panel.text}</pre>
          </>
        )}
      </div>
    </article>
  )
}
