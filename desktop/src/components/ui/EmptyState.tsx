import type { ReactNode } from 'react'

export interface EmptyStateProps {
  children: ReactNode
  className?: string
}

export function EmptyState({ children, className }: EmptyStateProps) {
  return (
    <div
      className={[
        'rounded-xl border border-dashed px-4 py-6 text-center text-[11.5px] text-[var(--text-muted)]',
        className,
      ]
        .filter(Boolean)
        .join(' ')}
      style={{ borderColor: 'var(--border-subtle)' }}
    >
      {children}
    </div>
  )
}
