import type { ButtonHTMLAttributes, ReactNode } from 'react'
import { Loader2 } from 'lucide-react'

export type ButtonVariant = 'primary' | 'secondary' | 'ghost' | 'danger'
export type ButtonSize = 'xs' | 'sm' | 'md'

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant
  size?: ButtonSize
  loading?: boolean
  icon?: ReactNode
}

const VARIANT_CLASS: Record<ButtonVariant, string> = {
  primary: 'aio-btn-primary',
  secondary: 'aio-btn-secondary',
  ghost: 'aio-btn-ghost',
  danger: 'aio-btn-danger',
}

const SIZE_CLASS: Record<ButtonSize, string> = {
  xs: 'h-6 px-2 text-[11px] rounded-[7px] gap-1',
  sm: 'h-7 px-2.5 text-[11.5px] rounded-[8px] gap-1.5',
  md: 'h-8 px-3.5 text-[12px] rounded-[9px] gap-1.5',
}

export function Button({
  variant = 'secondary',
  size = 'md',
  loading = false,
  icon,
  disabled,
  type = 'button',
  className,
  children,
  ...rest
}: ButtonProps) {
  return (
    <button
      type={type}
      disabled={disabled || loading}
      className={[
        'inline-flex shrink-0 items-center justify-center whitespace-nowrap select-none focus-visible:outline-2 focus-visible:outline-[var(--accent-border)]',
        VARIANT_CLASS[variant],
        SIZE_CLASS[size],
        className,
      ]
        .filter(Boolean)
        .join(' ')}
      {...rest}
    >
      {loading ? <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" /> : icon}
      {children}
    </button>
  )
}
