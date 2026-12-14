import { useId, useState } from 'react'
import { Check, ChevronUp, MessageCircleQuestion } from 'lucide-react'
import type { InputQuestion } from '../../types'

interface QuestionProps {
  agent: string
  questions: InputQuestion[]
  nonblocking?: boolean
  answered?: boolean
  unavailable?: boolean
  onAnswer: (answers: Record<string, string>) => Promise<void>
}

export function QuestionCard({ agent, questions, nonblocking, answered, unavailable, onAnswer }: QuestionProps) {
  const groupId = useId()
  const [entries, setEntries] = useState<{ text: string; choice?: number }[]>([])
  const [collapsed, setCollapsed] = useState(false)
  const values = questions.map((q, i) => {
    const entry = entries[i]
    return entry?.choice === undefined ? entry?.text ?? '' : q.options?.[entry.choice]?.label ?? ''
  })
  const [busy, setBusy] = useState(false)
  const [sent, setSent] = useState(false)
  const [error, setError] = useState('')
  const ready = questions.length > 0 && questions.every((_, i) => values[i]?.trim())
  const done = answered || sent

  function update(index: number, value: string | number) {
    setEntries((prev) => {
      const next = [...prev]
      next[index] = typeof value === 'number' ? { text: prev[index]?.text ?? '', choice: value } : { text: value }
      return next
    })
    setError('')
  }

  async function submit() {
    if (!ready || busy || done || unavailable) return
    setBusy(true)
    setError('')
    try {
      await onAnswer(Object.fromEntries(questions.map((q, i) => [q.id, values[i]])))
      setEntries([])
      setSent(true)
    } catch (err) {
      setError(err instanceof Error ? err.message : '回答发送失败，请重试。')
    } finally {
      setBusy(false)
    }
  }

  if (collapsed && !done && !unavailable) {
    return (
      <button type="button" className="flex w-full items-center gap-2 text-left text-[13px] text-[var(--text-secondary)]"
        onClick={() => setCollapsed(false)}>
        <MessageCircleQuestion size={15} className="shrink-0 text-[var(--accent)]" />
        <span className="truncate">{agent} · {questions[0]?.question}</span>
        <span className="shrink-0 text-[var(--accent)]">展开回答</span>
      </button>
    )
  }
  if (done || unavailable) {
    return (
      <details className="text-[13px] text-[var(--text-secondary)]">
        <summary className="cursor-pointer truncate">{done ? '已回答' : '成员已离开'} · {agent} · {questions[0]?.question}</summary>
        {questions.map((q) => <p key={q.id} className="mt-2 whitespace-pre-wrap wrap-anywhere">{q.question}</p>)}
      </details>
    )
  }
  return (
    <section className="my-2 max-w-[660px] rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-panel)] p-4 text-[13px] shadow-xs"
      aria-label={agent + ' 的提问'}>
      <div className="flex items-center gap-2 text-xs text-[var(--text-secondary)]">
        <MessageCircleQuestion size={16} className="text-[var(--accent)]" />
        <span className="truncate font-medium text-[var(--text-primary)]">{agent}</span>
        <span className="shrink-0">{nonblocking ? '可以稍后回答' : '正在等你回答'}</span>
        {nonblocking && (
          <button type="button" className="ml-auto rounded-md p-1 hover:bg-[var(--bg-hover)]"
            aria-label="收起提问" disabled={busy} onClick={() => setCollapsed(true)}><ChevronUp size={14} /></button>
        )}
      </div>
      {questions.map((q, i) => {
        const options = q.options ?? []
        const selection = entries[i]?.choice
        return (
          <fieldset key={q.id} disabled={busy} className="mt-4 min-w-0 space-y-1.5">
            <legend className="mb-2 whitespace-pre-wrap font-medium leading-6 wrap-anywhere">
              {questions.length > 1 && <span className="mr-2 text-[var(--text-muted)]">{i + 1}.</span>}
              {q.header && <span className="mr-2 text-[var(--text-secondary)]">{q.header}</span>}
              {q.question}
            </legend>
            {options.map((option, idx) => (
              <label key={idx} className="flex cursor-pointer items-center gap-3 rounded-xl border px-3 py-2.5 transition-colors hover:bg-[var(--bg-hover)]"
                style={{ borderColor: selection === idx ? 'var(--accent-border)' : 'var(--border-subtle)',
                  backgroundColor: selection === idx ? 'var(--accent-soft)' : undefined }}>
                <input type="radio" name={groupId + i} checked={selection === idx} value={option.label}
                  className="size-3.5 shrink-0 appearance-none rounded-full border border-[var(--border-strong)] checked:border-4 checked:border-[var(--accent)]"
                  onChange={() => update(i, idx)} />
                <span className="min-w-0 wrap-anywhere">{option.label}
                  {option.description && <span className="mt-0.5 block text-xs text-[var(--text-secondary)]">{option.description}</span>}
                </span>
              </label>
            ))}
            <input className="w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-3 py-2.5 outline-none focus:border-[var(--accent)]"
              type={q.isSecret ? 'password' : 'text'} autoComplete="off" aria-label={q.question + ' 自定义回答'}
              placeholder={options.length ? '或填写自己的回答' : '输入回答'}
              value={selection === undefined ? entries[i]?.text ?? '' : ''} onFocus={() => { if (entries[i]?.text) update(i, entries[i].text) }} onChange={(e) => update(i, e.target.value)} />
          </fieldset>
        )
      })}
      <div className="mt-3 flex flex-wrap items-center justify-end gap-3">
        {error && <p role="alert" className="mr-auto text-xs text-rose-500">{error}</p>}
        <button type="button" className="aio-btn-primary inline-flex items-center gap-1.5 rounded-lg px-3 py-2 text-xs"
          disabled={!ready || busy} onClick={() => void submit()}>
          <Check size={14} />{busy ? '提交中…' : '提交回答'}
        </button>
      </div>
    </section>
  )
}
