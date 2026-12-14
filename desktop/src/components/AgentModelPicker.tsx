import { useEffect, useId, useMemo, useSyncExternalStore } from 'react'
import { RefreshCw } from 'lucide-react'
import { modelChoices } from '../utils/modelChoices'
import { SelectField } from './SelectField'
import { emptyCatalog, modelCatalogEntry } from '../services/modelCatalog'
import { useAppStore } from '../stores/appStore'

const subscribeToEmpty = () => () => {}
const getEmptySnapshot = () => emptyCatalog
const levelLabels: Record<string, string> = {
  '': '跟随默认', none: '关闭', minimal: '极低', low: '低', medium: '中', high: '高', xhigh: '特高', max: '最大', ultra: 'Ultra',
}

export function AgentModelPicker({ agent, value, effort, onChange, inline, columns, disabled, accessibleLabel, title }: {
  agent: string
  value: string
  effort?: string
  onChange: (model: string, effort: string) => void
  inline?: boolean
  columns?: boolean
  disabled?: boolean
  accessibleLabel?: string
  title?: string
}) {
  const client = useAppStore((s) => s.client)
  const fieldId = useId()
  const effortId = useId()
  const entry = client && agent ? modelCatalogEntry(client, agent) : undefined
  const { catalog, error } = useSyncExternalStore(entry?.subscribe ?? subscribeToEmpty, entry?.getSnapshot ?? getEmptySnapshot)
  useEffect(() => {
    void entry?.load()
  }, [entry])

  const loading = !catalog && !error
  const choices = useMemo(() => catalog ? modelChoices(agent, catalog) : [], [agent, catalog])
  const selected = choices.find((c) => c.initial.model === value || c.levels.some((l) => l.model === value))
  const levels = selected?.levels ?? []
  const level = levels.find((l) => l.model === value && l.effort === (effort || ''))
  const effortValue = level?.value ?? effort ?? ''
  const effortPlaceholder = effort ? levelLabels[effort] ?? effort : !value || loading ? '跟随默认' : '—'
  const rowClass = inline ? 'aio-agent-model-row' : 'min-w-0 space-y-1'
  const message = error || (catalog?.stale ? '正在使用上次读取的模型列表' : catalog && !choices.length ? '该 Agent 暂无可选模型' : '')
  const fieldProps = {
    compact: inline,
    anchorSide: inline ? 'top' as const : 'bottom' as const,
    className: inline ? 'aio-agent-model-trigger' : undefined,
  }
  return (
    <div className={inline ? 'mt-2 space-y-1.5 text-[11px]' : columns ? 'grid grid-cols-[minmax(0,2fr)_minmax(0,1fr)] gap-2 text-xs' : 'space-y-1.5 text-xs'}>
      <div className={rowClass}>
        <div className="flex items-center gap-1" style={{ color: 'var(--text-muted)' }}>
          <label htmlFor={fieldId}>模型</label>
          {message && (
            <>
              <span role="status" className="sr-only">{message}</span>
              <button type="button" aria-label={`${agent} 重新读取模型`} title={`${message}，点击重试`}
                className="rounded p-0.5 hover:bg-[var(--bg-hover)]" onClick={() => void entry?.load(true)}>
                <RefreshCw className="h-3 w-3" aria-hidden="true" />
              </button>
            </>
          )}
        </div>
        <SelectField
          {...fieldProps}
          id={fieldId}
          label={accessibleLabel ?? `${agent} 模型`}
          busy={loading}
          title={message || title}
          value={selected?.value ?? value}
          disabled={disabled || loading || (!value && !choices.length)}
          onChange={(id) => {
            const next = choices.find((c) => c.value === id)
            onChange(next?.initial.model ?? '', next?.initial.effort ?? '')
          }}
          options={[
            { value: '', label: '跟随 Agent 默认' },
            ...(value && !selected ? [{ value, label: value, disabled: true }] : []),
            ...choices.map((c) => ({ value: c.value, label: c.label })),
          ]}
        />
      </div>
      <div className={rowClass}>
        <label htmlFor={effortId} className="block" style={{ color: 'var(--text-muted)' }}>推理强度</label>
        <SelectField
          {...fieldProps}
          id={effortId}
          label={`${accessibleLabel ?? agent}推理强度`}
          title={levels.length ? title : loading ? '正在读取模型' : !value ? '选择具体模型后可配置推理强度' : '当前模型没有可选推理强度'}
          disabled={disabled || !levels.length}
          value={effortValue}
          options={[
            ...(!level && (effort || !levels.length) ? [{ value: effortValue, label: effortPlaceholder, disabled: true }] : []),
            ...levels.map((l) => ({ value: l.value, label: levelLabels[l.value] ?? l.value })),
          ]}
          onChange={(id) => {
            const next = levels.find((l) => l.value === id)
            if (next) onChange(next.model, next.effort)
          }}
        />
      </div>
    </div>
  )
}
