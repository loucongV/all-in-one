import type { ITheme } from '@xterm/xterm'

export type ThemePresetId = 'multica-light'

interface ThemePreset {
  id: ThemePresetId
  isDark: boolean
  cssVars: Record<string, string>
  xterm: ITheme
}

const DEFAULT_THEME: ThemePreset = {
  id: 'multica-light',
  isDark: false,
  cssVars: {
    '--bg-shell': '#efeff3',
    '--bg-canvas': '#ffffff',
    '--bg-chrome': '#ffffff',
    '--bg-panel': '#f5f5f7',
    '--bg-elevated': 'rgba(255, 255, 255, 0.86)',
    '--bg-surface': 'rgba(0, 0, 0, 0.045)',
    '--bg-agent-bubble': '#f5f5f7',
    '--bg-user-bubble': 'linear-gradient(180deg, #1a8cff 0%, #007aff 100%)',
    '--fg-user-bubble': '#ffffff',
    '--bg-code': '#f5f5f7',
    '--bg-hover': 'rgba(0, 0, 0, 0.042)',
    '--bg-active': 'rgba(0, 122, 255, 0.095)',
    '--sidebar-active-bg': '#ffffff',
    '--sidebar-active-fg': '#1d1d1f',
    '--sidebar-active-shadow': '0 1px 3px rgba(0, 0, 0, 0.08), 0 0 0 0.5px rgba(0, 0, 0, 0.05)',
    '--canvas-sheet-shadow': '0 2px 16px rgba(0, 0, 0, 0.045), 0 0 0 0.5px rgba(0, 0, 0, 0.075)',
    '--border-subtle': 'rgba(0, 0, 0, 0.075)',
    '--border-strong': 'rgba(0, 0, 0, 0.14)',
    '--border-active': 'rgba(0, 122, 255, 0.42)',
    '--highlight-top': 'rgba(255, 255, 255, 0.94)',
    '--text-primary': '#1d1d1f',
    '--text-secondary': '#6e6e73',
    '--text-muted': '#86868b',
    '--accent': '#007aff',
    '--accent-soft': 'rgba(0, 122, 255, 0.09)',
    '--accent-border': 'rgba(0, 122, 255, 0.24)',
    '--btn-primary-bg': '#007aff',
    '--btn-primary-bg-hover': '#0071e3',
    '--btn-primary-fg': '#ffffff',
    '--composer-bg': 'rgba(255, 255, 255, 0.84)',
    '--composer-shadow': '0 8px 30px rgba(0, 0, 0, 0.07), 0 1.5px 4px rgba(0, 0, 0, 0.04)',
    '--modal-shadow': '0 22px 60px rgba(0, 0, 0, 0.14), 0 4px 14px rgba(0, 0, 0, 0.06), 0 0 0 0.5px rgba(0, 0, 0, 0.08)',
  },
  xterm: {
    background: '#ffffff',
    foreground: '#09090b',
    cursor: '#09090b',
    cursorAccent: '#ffffff',
    selectionBackground: 'rgba(24, 24, 27, 0.14)',
    black: '#09090b',
    red: '#dc2626',
    green: '#15803d',
    yellow: '#a16207',
    blue: '#1d4ed8',
    magenta: '#3f3f46',
    cyan: '#0e7490',
    white: '#27272a',
    brightBlack: '#52525b',
    brightRed: '#dc2626',
    brightGreen: '#16a34a',
    brightYellow: '#ca8a04',
    brightBlue: '#2563eb',
    brightMagenta: '#52525b',
    brightCyan: '#0891b2',
    brightWhite: '#09090b',
  },
}

export function getThemePreset(_id?: string): ThemePreset {
  return DEFAULT_THEME
}

export function applyThemePreset(_id?: ThemePresetId): void {
  const root = document.documentElement
  root.classList.remove('dark')
  root.classList.add('light')
  for (const [k, v] of Object.entries(DEFAULT_THEME.cssVars)) {
    root.style.setProperty(k, v)
  }
}
