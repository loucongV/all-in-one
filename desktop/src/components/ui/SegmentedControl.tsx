export interface SegmentOption<T extends string = string> {
  value: T
  label: string
  title?: string
}

export interface SegmentedControlProps<T extends string = string> {
  options: Array<SegmentOption<T>>
  value: T
  onChange: (value: T) => void
  compact?: boolean
  className?: string
}

export function SegmentedControl<T extends string = string>({
  options,
  value,
  onChange,
  compact = false,
  className,
}: SegmentedControlProps<T>) {
  return (
    <div className={['flex gap-1.5', className].filter(Boolean).join(' ')} role="radiogroup">
      {options.map((opt) => {
        const active = value === opt.value
        return (
          <button
            key={opt.value}
            type="button"
            role="radio"
            aria-checked={active}
            data-active={active ? 'true' : 'false'}
            title={opt.title}
            onClick={() => onChange(opt.value)}
            className={[
              'aio-segment-btn flex-1 whitespace-nowrap',
              compact ? 'px-2 py-1 text-[11px]' : 'px-2.5 py-1.5 text-[11.5px]',
            ].join(' ')}
          >
            {opt.label}
          </button>
        )
      })}
    </div>
  )
}
