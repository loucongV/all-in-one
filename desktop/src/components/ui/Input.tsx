import type { InputHTMLAttributes, LabelHTMLAttributes, TextareaHTMLAttributes } from 'react'

export function FieldLabel({ className, ...rest }: LabelHTMLAttributes<HTMLLabelElement>) {
  return (
    <label
      className={['mb-1 block text-[11.5px] font-medium text-[var(--text-secondary)]', className]
        .filter(Boolean)
        .join(' ')}
      {...rest}
    />
  )
}

export interface TextInputProps extends InputHTMLAttributes<HTMLInputElement> {
  compact?: boolean
}

export function TextInput({ compact = false, className, ...rest }: TextInputProps) {
  return (
    <input
      className={[
        'aio-input',
        compact ? 'px-2 py-1 text-[12px]' : 'px-2.5 py-1.5',
        className,
      ]
        .filter(Boolean)
        .join(' ')}
      {...rest}
    />
  )
}

export interface TextAreaProps extends TextareaHTMLAttributes<HTMLTextAreaElement> {
  compact?: boolean
}

export function TextArea({ compact = false, className, ...rest }: TextAreaProps) {
  return (
    <textarea
      className={[
        'aio-input resize-y',
        compact ? 'px-2 py-1.5 text-[12px]' : 'px-2.5 py-2',
        className,
      ]
        .filter(Boolean)
        .join(' ')}
      {...rest}
    />
  )
}
