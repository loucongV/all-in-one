import type { Run } from '../types'
import { runLabel } from '../utils/format'

interface AvatarTone {
  lightBg: string
  lightBorder: string
  lightFg: string
  darkBg: string
  darkBorder: string
  darkFg: string
}

const AGENT_TONES: Record<string, AvatarTone> = {
  codex: {
    lightBg: '#eef3fc',
    lightBorder: '#d8e3f8',
    lightFg: '#1f4999',
    darkBg: '#1c2638',
    darkBorder: '#2c3d59',
    darkFg: '#93b4f5',
  },
  agy: {
    lightBg: '#f2effb',
    lightBorder: '#e2dbf6',
    lightFg: '#584299',
    darkBg: '#272138',
    darkBorder: '#3b3254',
    darkFg: '#c2b0f7',
  },
  claude: {
    lightBg: '#faf1ea',
    lightBorder: '#eedcc9',
    lightFg: '#b85c2b',
    darkBg: '#30241b',
    darkBorder: '#4b3728',
    darkFg: '#ebae82',
  },
  cursor: {
    lightBg: '#ebf5f4',
    lightBorder: '#d2eae6',
    lightFg: '#18665e',
    darkBg: '#1a2c2a',
    darkBorder: '#2a4541',
    darkFg: '#80cfc6',
  },
  kimi: {
    lightBg: '#edf6f0',
    lightBorder: '#d4eadb',
    lightFg: '#226943',
    darkBg: '#1a2d22',
    darkBorder: '#2a4736',
    darkFg: '#86d6a6',
  },
  opencode: {
    lightBg: '#eef0f6',
    lightBorder: '#dce0ec',
    lightFg: '#3f4968',
    darkBg: '#232633',
    darkBorder: '#353a4d',
    darkFg: '#b4bdd9',
  },
}

const FALLBACK_TONE: AvatarTone = {
  lightBg: '#f0f2f5',
  lightBorder: '#e0e4eb',
  lightFg: '#4b5563',
  darkBg: '#272930',
  darkBorder: '#373a44',
  darkFg: '#cbd5e1',
}

export function getAgentTone(agent?: string): AvatarTone {
  const key = (agent || '').toLowerCase()
  return AGENT_TONES[key] ?? FALLBACK_TONE
}

/** Crisp authentic CLI brand vector marks (OpenAI Codex, Antigravity/Gemini, Claude, Cursor, Kimi, OpenCode) */
export function AgentBrandIcon({
  agent,
  className = 'h-4 w-4',
}: {
  agent?: string
  className?: string
}) {
  const key = (agent || '').toLowerCase()

  // OpenAI Codex — iconic 6-petal interwoven blossom
  if (key === 'codex') {
    return (
      <svg viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden="true">
        <path d="M22.282 9.821a5.985 5.985 0 0 0-.516-4.91 6.046 6.046 0 0 0-6.51-2.9A6.065 6.065 0 0 0 4.981 4.18a5.985 5.985 0 0 0-3.998 2.9 6.046 6.046 0 0 0 .743 7.097 5.98 5.98 0 0 0 .51 4.911 6.051 6.051 0 0 0 6.515 2.9A5.985 5.985 0 0 0 13.26 24a6.056 6.056 0 0 0 5.772-4.206 5.99 5.99 0 0 0 3.997-2.9 6.056 6.056 0 0 0-.747-7.073zM13.26 22.43a4.476 4.476 0 0 1-2.876-1.04l.141-.081 4.779-2.758a.795.795 0 0 0 .392-.681v-6.737l2.02 1.168a.071.071 0 0 1 .038.052v5.583a4.504 4.504 0 0 1-4.494 4.494zM3.6 18.304a4.47 4.47 0 0 1-.535-3.014l.142.085 4.783 2.759a.771.771 0 0 0 .78 0l5.843-3.369v2.332a.08.08 0 0 1-.033.062L9.74 19.95a4.5 4.5 0 0 1-6.14-1.646zM2.34 7.896a4.485 4.485 0 0 1 2.366-1.973V11.6a.766.766 0 0 0 .388.676l5.815 3.355-2.02 1.168a.076.076 0 0 1-.071 0l-4.83-2.786A4.504 4.504 0 0 1 2.34 7.872zm16.597 3.855l-5.833-3.387L15.119 7.2a.076.076 0 0 1 .071 0l4.83 2.791a4.494 4.494 0 0 1-.676 8.105v-5.678a.79.79 0 0 0-.407-.667zm2.01-3.023l-.141-.085-4.774-2.782a.776.776 0 0 0-.785 0L9.409 9.23V6.897a.066.066 0 0 1 .028-.061l4.83-2.787a4.5 4.5 0 0 1 6.68 4.66zm-12.64 4.135l-2.02-1.164a.08.08 0 0 1-.038-.057V6.075a4.5 4.5 0 0 1 7.375-3.453l-.142.08L8.704 5.46a.795.795 0 0 0-.393.681zm1.097-2.365l2.602-1.5 2.607 1.5v2.999l-2.597 1.5-2.607-1.5z" />
      </svg>
    )
  }

  // Google Antigravity (agy) — iconic 4-point Gemini / Antigravity sparkle star
  if (key === 'agy' || key === 'antigravity' || key === 'gemini') {
    return (
      <svg viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden="true">
        <path d="M12 1.75c.42 5.45 4.8 9.83 10.25 10.25-5.45.42-9.83 4.8-10.25 10.25-.42-5.45-4.8-9.83-10.25-10.25C7.2 11.58 11.58 7.2 12 1.75z" />
      </svg>
    )
  }

  // Anthropic Claude — iconic Claude sunburst asterisk
  if (key === 'claude') {
    return (
      <svg viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden="true">
        <path d="M12 2.2c.55 0 1 .45 1 1v5.1l3.6-3.6a1 1 0 1 1 1.42 1.42l-3.6 3.6h5.1a1 1 0 1 1 0 2h-5.1l3.6 3.6a1 1 0 1 1-1.42 1.42l-3.6-3.6v5.1a1 1 0 1 1-2 0v-5.1l-3.6 3.6a1 1 0 1 1-1.42-1.42l3.6-3.6H4.48a1 1 0 1 1 0-2h5.1l-3.6-3.6A1 1 0 1 1 7.4 4.7l3.6 3.6V3.2c0-.55.45-1 1-1z" />
      </svg>
    )
  }

  // Cursor — iconic isometric 3D cube with directional facet
  if (key === 'cursor') {
    return (
      <svg viewBox="0 0 24 24" fill="none" className={className} aria-hidden="true">
        <path
          d="M12 2.2 20.5 7v10L12 21.8 3.5 17V7L12 2.2z"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinejoin="round"
        />
        <path
          d="M12 2.2v9.8m0 0 8.5-5M12 12l8.5 5M12 12v9.8"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinecap="round"
          strokeLinejoin="round"
          opacity="0.55"
        />
        <path d="M12 12 20.5 7v10L12 12z" fill="currentColor" opacity="0.35" />
      </svg>
    )
  }

  // Moonshot Kimi — crisp crescent moon + star
  if (key === 'kimi') {
    return (
      <svg viewBox="0 0 24 24" fill="currentColor" className={className} aria-hidden="true">
        <path d="M14.8 3.4a8.8 8.8 0 1 0 5.8 14.3A7.2 7.2 0 0 1 14.8 3.4z" />
        <circle cx="18.2" cy="6.6" r="1.5" />
      </svg>
    )
  }

  // OpenCode / generic CLI — crisp terminal prompt >_
  if (key === 'opencode') {
    return (
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round" strokeLinejoin="round" className={className} aria-hidden="true">
        <polyline points="5 7 11 12 5 17" />
        <line x1="13" y1="17" x2="19" y2="17" />
      </svg>
    )
  }

  return (
    <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className={className} aria-hidden="true">
      <rect x="4" y="6" width="16" height="12" rx="3" />
      <circle cx="9.5" cy="12" r="1.2" fill="currentColor" />
      <circle cx="14.5" cy="12" r="1.2" fill="currentColor" />
    </svg>
  )
}

export function AgentAvatar({
  agent,
  label,
  isDark = false,
  size = 'md',
  onClick,
  title,
}: {
  agent?: string
  label?: string
  isDark?: boolean
  size?: 'sm' | 'md' | 'lg'
  onClick?: () => void
  title?: string
}) {
  const tone = getAgentTone(agent || label)
  const dims =
    size === 'sm'
      ? 'h-7 w-7 rounded-lg'
      : size === 'lg'
        ? 'h-11 w-11 rounded-xl'
        : 'h-9 w-9 rounded-[10px]'
  const iconSize =
    size === 'sm' ? 'h-3.5 w-3.5' : size === 'lg' ? 'h-5 w-5' : 'h-[18px] w-[18px]'

  const style = {
    backgroundColor: isDark ? tone.darkBg : tone.lightBg,
    borderColor: isDark ? tone.darkBorder : tone.lightBorder,
    color: isDark ? tone.darkFg : tone.lightFg,
  }

  if (onClick) {
    return (
      <button
        type="button"
        onClick={onClick}
        title={title}
        className={`flex shrink-0 items-center justify-center border transition hover:brightness-95 ${dims}`}
        style={style}
      >
        <AgentBrandIcon agent={agent || label} className={iconSize} />
      </button>
    )
  }

  return (
    <div
      title={title}
      className={`flex shrink-0 items-center justify-center border ${dims}`}
      style={style}
    >
      <AgentBrandIcon agent={agent || label} className={iconSize} />
    </div>
  )
}

export function UserAvatar({ isDark = false }: { isDark?: boolean }) {
  return (
    <div
      className="flex h-9 w-9 shrink-0 items-center justify-center rounded-[10px] border text-[12px] font-medium"
      style={{
        backgroundColor: isDark ? '#2b2d36' : '#1f2329',
        borderColor: isDark ? '#3c3f4c' : '#1f2329',
        color: '#f8fafc',
      }}
    >
      我
    </div>
  )
}

/** Two recognizable marks, or the first member and a count for larger teams. */
export function GroupAvatar({ runs, title, isDark }: { runs: Run[]; title: string; isDark: boolean }) {
  const single = runs.length < 2
  const label = runs.map(runLabel).join('、') || title
  return (
    <span className="aio-team-avatar" role="img" aria-label={label} title={label}>
      {!runs.length && <span className="aio-team-mark">{title.slice(0, 1).toUpperCase()}</span>}
      {runs.slice(0, runs.length > 2 ? 1 : 2).map((run) => {
        const tone = getAgentTone(run.agent)
        return (
          <span key={run.id} className="aio-team-mark" style={{
            backgroundColor: isDark ? tone.darkBg : tone.lightBg,
            color: isDark ? tone.darkFg : tone.lightFg,
          }}>
            <AgentBrandIcon agent={run.agent} className={single ? 'size-[15px]' : 'size-3'} />
          </span>
        )
      })}
      {runs.length > 2 && <span className="aio-team-mark aio-team-extra">{runs.length > 100 ? '99+' : `+${runs.length - 1}`}</span>}
    </span>
  )
}
