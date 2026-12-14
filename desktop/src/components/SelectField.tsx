import { Listbox, ListboxButton, ListboxOption, ListboxOptions } from '@headlessui/react'
import { useId } from 'react'
import { Check, ChevronDown, LoaderCircle } from 'lucide-react'

interface SelectOption {
  value: string
  label: string
  detail?: string
  disabled?: boolean
}

interface SelectFieldProps {
  id?: string
  label: string
  value: string
  options: SelectOption[]
  onChange: (value: string) => void
  compact?: boolean
  disabled?: boolean
  busy?: boolean
  title?: string
  className?: string
  anchorSide?: 'top' | 'bottom'
}

export function SelectField({
  id, label, value, options, onChange, compact, disabled, busy, title, className, anchorSide = 'bottom',
}: SelectFieldProps) {
  const selectionId = useId()
  const current = options.find((option) => option.value === value)
  const Chevron = busy ? LoaderCircle : ChevronDown
  return (
    <Listbox value={value} onChange={onChange} disabled={disabled || !options.length}>
      <ListboxButton
        id={id}
        type="button"
        aria-label={label}
        aria-busy={busy}
        aria-describedby={selectionId}
        title={title ?? current?.detail}
        className={['aio-select-trigger', compact && 'aio-select-compact', className].filter(Boolean).join(' ')}
      >
        <span id={selectionId} className="truncate">{current?.label ?? '请选择'}</span>
        {current?.detail && <span className="aio-select-detail truncate">{current.detail}</span>}
        <Chevron className={busy ? 'aio-select-chevron animate-spin' : 'aio-select-chevron'} aria-hidden="true" />
      </ListboxButton>
      <ListboxOptions
        anchor={{ to: `${anchorSide} ${compact ? 'end' : 'start'}`, gap: 5, padding: 8 }}
        modal={false}
        aria-label={label}
        className={compact ? 'aio-menu-surface aio-select-menu aio-select-menu-compact' : 'aio-menu-surface aio-select-menu'}
      >
        {() => (
          <>
            {options.map((option) => (
              <ListboxOption
                key={option.value}
                value={option.value}
                disabled={option.disabled}
                className="aio-select-option"
                title={option.detail ?? option.label}
              >
                <span className="min-w-0">
                  <span className="block [overflow-wrap:anywhere]">{option.label}</span>
                  {option.detail && <span className="aio-select-detail block truncate">{option.detail}</span>}
                </span>
                {option.value === value && <Check className="aio-select-check" aria-hidden="true" />}
              </ListboxOption>
            ))}
          </>
        )}
      </ListboxOptions>
    </Listbox>
  )
}
