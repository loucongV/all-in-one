import type { HTMLAttributes } from 'react'

export type BadgeTone = 'neutral' | 'accent' | 'success' | 'warning' | 'danger'

export interface BadgeProps extends HTMLAttributes<HTMLSpanElement> {
  tone?: BadgeTone
}

const TONE_CLASS: Record<BadgeTone, string> = {
  neutral: 'aio-badge-neutral',
  accent: 'aio-badge-accent',
  success: 'aio-badge-success',
  warning: 'aio-badge-warning',
  danger: 'aio-badge-danger',
}

export function Badge({ tone = 'neutral', className, ...rest }: BadgeProps) {
  return (
    <span
      className={['aio-badge', TONE_CLASS[tone], className].filter(Boolean).join(' ')}
      {...rest}
    />
  )
}
