import { lazy, Suspense, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Terminal, type ILink } from '@xterm/xterm'
import { FitAddon } from '@xterm/addon-fit'
import { SearchAddon } from '@xterm/addon-search'
import { WebLinksAddon } from '@xterm/addon-web-links'
import { Unicode11Addon } from '@xterm/addon-unicode11'
import { isImagePath } from '../../components/ImagePreview'
import {
  ArrowDown,
  ChevronDown,
  ChevronUp,
  ClipboardPaste,
  Columns2,
  Copy,
  Eraser,
  ImagePlus,
  Rows2,
  Search,
  X,
} from 'lucide-react'
const FilePreviewModal = lazy(() =>
  import('../../components/FilePreviewModal').then((m) => ({ default: m.FilePreviewModal })),
)
import {
  base64ToBytes,
  stringToBase64,
  type DaemonClient,
} from '../../services/daemon'
import { useAppStore } from '../../stores/appStore'
import { getThemePreset } from '../../theme/presets'
import type { FilePreviewTarget, PTYMessage, ThemeMode } from '../../types'
import type { LeafNode } from './paneTree'

// Split operations preserve the leaf object. When the pane closes its view can be collected.
const paneViews = new WeakMap<LeafNode, {
  query: string
  caseSensitive: boolean
  useRegex: boolean
  previewFile: FilePreviewTarget | null
  previewImage: PreviewImageState | null
  scrollOffset: number
}>()

interface XTermViewProps {
  client: DaemonClient
  pane: LeafNode
  theme: ThemeMode
  rootDir?: string
  focused: boolean
  searchOpen: boolean
  onOpenSearch?: () => void
  onCloseSearch: () => void
  onFocus?: () => void
  onTitleChange?: (title: string) => void
  onSplitRight?: () => void
  onSplitDown?: () => void
  unavailableAction?: {
    label: string
    onClick: () => void
    autoTrigger?: boolean
    recovering?: boolean
  }
}

async function copyTextReliable(text: string): Promise<boolean> {
  if (!text) return false
  try {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text)
      return true
    }
  } catch {
    // fallback below
  }
  try {
    const ta = document.createElement('textarea')
    ta.value = text
    ta.style.position = 'fixed'
    ta.style.left = '-9999px'
    document.body.appendChild(ta)
    ta.focus()
    ta.select()
    const ok = document.execCommand('copy')
    document.body.removeChild(ta)
    return ok
  } catch {
    return false
  }
}

function readBlobAsDataURL(blob: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onload = () => resolve(String(reader.result || ''))
    reader.onerror = () => reject(new Error('读取图片失败'))
    reader.readAsDataURL(blob)
  })
}

interface PreviewImageState {
  path: string
  previewUrl: string
  name: string
}

function parseClickableTarget(raw: string): {
  kind: 'web' | 'image' | 'file'
  target: string
  line?: number
  endLine?: number
} {
  const trimmed = raw.trim().replace(/^['"`(<]+|[.,;:!?)'"`>]+$/g, '')
  if (/^https?:\/\//i.test(trimmed)) {
    return { kind: 'web', target: trimmed }
  }
  let clean = trimmed
  if (/^file:\/\//i.test(clean)) {
    try {
      clean = decodeURIComponent(clean.replace(/^file:\/\//i, ''))
    } catch {
      clean = clean.replace(/^file:\/\//i, '')
    }
  }
  let line: number | undefined
  let endLine: number | undefined
  const hashRange = /#L(\d+)(?:-L?(\d+))?$/i.exec(clean)
  if (hashRange) {
    line = Number(hashRange[1])
    if (hashRange[2]) endLine = Number(hashRange[2])
    clean = clean.slice(0, hashRange.index)
  } else {
    const colonLine = /:(\d+)(?:[-:](\d+))?$/.exec(clean)
    if (colonLine) {
      line = Number(colonLine[1])
      if (colonLine[2]) endLine = Number(colonLine[2])
      clean = clean.slice(0, colonLine.index)
    }
  }
  if (isImagePath(clean)) {
    return { kind: 'image', target: clean }
  }
  return { kind: 'file', target: clean, line, endLine }
}

// Bare absolute or relative workspace paths with code/image extensions.
// Longest extensions come first + negative lookahead (?![A-Za-z0-9_]) so .tsx never truncates to .ts!
const FILE_OR_IMG_LINK_RE =
  /(?<![\w.-])(?:\/[A-Za-z0-9_.@+\-/]+|(?:[A-Za-z0-9_.-]+\/)+[A-Za-z0-9_.-]+)\.(?:tsx|ts|jsx|js|mjs|cjs|go|java|kt|py|rs|rb|php|cpp|cc|c|hpp|h|cs|swift|bash|zsh|sh|sql|json|yaml|yml|toml|xml|html|scss|css|md|txt|env|ini|conf|log|gradle|pom|proto|vue|svelte|jpeg|jpg|png|webp|gif|svg)(?![A-Za-z0-9_])(?:(?::\d+(?:[-:]\d+)?)|(?:#L\d+(?:-L?\d+)?))?/gi

function shellQuoteIfNeeded(p: string): string {
  if (/[\s"'()$`\\;&|<>]/.test(p)) {
    return `'${p.replace(/'/g, "'\\''")}'`
  }
  return p
}

export function XTermView({
  client,
  pane,
  theme,
  rootDir = '',
  focused,
  searchOpen,
  onOpenSearch,
  onCloseSearch,
  onFocus,
  onTitleChange,
  onSplitRight,
  onSplitDown,
  unavailableAction,
}: XTermViewProps) {
  const sessionId = pane.terminalId
  const [view] = useState(() => paneViews.get(pane) ?? {
    query: '', caseSensitive: false, useRegex: false,
    previewFile: null, previewImage: null, scrollOffset: 0,
  })
  const terminalFontSize = useAppStore((s) => s.terminalFontSize)
  const adjustTerminalFontSize = useAppStore((s) => s.adjustTerminalFontSize)
  const resetTerminalFontSize = useAppStore((s) => s.resetTerminalFontSize)

  const containerRef = useRef<HTMLDivElement | null>(null)
  const termRef = useRef<Terminal | null>(null)
  const fitAddonRef = useRef<FitAddon | null>(null)
  const wsRef = useRef<WebSocket | null>(null)
  const searchAddonRef = useRef<SearchAddon | null>(null)
  const searchInputRef = useRef<HTMLInputElement | null>(null)
  const onOpenSearchRef = useRef(onOpenSearch)
  onOpenSearchRef.current = onOpenSearch
  const onTitleChangeRef = useRef(onTitleChange)
  onTitleChangeRef.current = onTitleChange

  const [wsState, setWsState] = useState<'connecting' | 'open' | 'closed' | 'unavailable'>('connecting')
  const [reconnectSeq, setReconnectSeq] = useState(0)
  const [query, setQuery] = useState(view.query)
  const [caseSensitive, setCaseSensitive] = useState(view.caseSensitive)
  const [useRegex, setUseRegex] = useState(view.useRegex)
  const [scrolledUp, setScrolledUp] = useState(false)
  const [hasUnreadOutput, setHasUnreadOutput] = useState(false)
  const [dragOver, setDragOver] = useState(false)
  const [toast, setToast] = useState<string | null>(null)
  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number } | null>(null)
  const [previewImage, setPreviewImage] = useState<PreviewImageState | null>(view.previewImage)
  const [previewFile, setPreviewFile] = useState<FilePreviewTarget | null>(view.previewFile)

  useLayoutEffect(() => {
    Object.assign(view, { query, caseSensitive, useRegex, previewFile, previewImage })
    paneViews.set(pane, view)
  }, [pane, view, query, caseSensitive, useRegex, previewFile, previewImage])

  const rootDirRef = useRef(rootDir)
  rootDirRef.current = rootDir

  const openDetectedLink = useCallback(
    (rawURI: string) => {
      const parsed = parseClickableTarget(rawURI)
      if (parsed.kind === 'web') {
        if (window.aioDesktop?.openExternal) {
          void window.aioDesktop.openExternal(parsed.target)
        } else {
          window.open(parsed.target, '_blank', 'noopener,noreferrer')
        }
        return
      }
      if (parsed.kind === 'image') {
        const name = parsed.target.split('/').pop() || parsed.target
        setPreviewImage({
          path: parsed.target,
          previewUrl: client.fsImageURL(parsed.target, rootDirRef.current),
          name,
        })
        return
      }
      setPreviewFile({
        path: parsed.target,
        rootDir: rootDirRef.current,
        line: parsed.line,
        endLine: parsed.endLine,
      })
    },
    [client],
  )
  const openDetectedLinkRef = useRef(openDetectedLink)
  openDetectedLinkRef.current = openDetectedLink

  const scrolledUpRef = useRef(false)
  scrolledUpRef.current = scrolledUp
  const pinnedToBottomRef = useRef(true)

  const flashToast = useCallback((msg: string) => {
    setToast(msg)
    window.setTimeout(() => setToast((cur) => (cur === msg ? null : cur)), 1800)
  }, [])

  const sendRawInput = useCallback((text: string) => {
    const ws = wsRef.current
    if (!text || !ws || ws.readyState !== WebSocket.OPEN) return
    const msg: PTYMessage = { type: 'input', data: stringToBase64(text) }
    ws.send(JSON.stringify(msg))
  }, [])

  const uploadAndPasteImage = useCallback(
    async (file: File) => {
      try {
        flashToast('正在粘贴图片…')
        const dataURL = await readBlobAsDataURL(file)
        const saved = await client.saveClipboardImage(dataURL, file.type || 'image/png', file.name || '')
        sendRawInput(shellQuoteIfNeeded(saved.path) + ' ')
        flashToast('已贴入图片（点击路径可预览大图）')
        termRef.current?.focus()
      } catch (err) {
        flashToast(`贴图失败: ${err instanceof Error ? err.message : String(err)}`)
      }
    },
    [client, flashToast, sendRawInput],
  )

  const handlePasteFromClipboard = useCallback(async () => {
    try {
      if (navigator.clipboard?.read) {
        const items = await navigator.clipboard.read()
        for (const item of items) {
          const imgType = item.types.find((t) => t.startsWith('image/'))
          if (imgType) {
            const blob = await item.getType(imgType)
            await uploadAndPasteImage(new File([blob], 'clipboard.png', { type: imgType }))
            return
          }
        }
      }
      if (navigator.clipboard?.readText) {
        const text = await navigator.clipboard.readText()
        if (text) {
          termRef.current?.paste(text)
          termRef.current?.focus()
        }
      }
    } catch {
      flashToast('浏览器未授权剪贴板读取，请直接按 Ctrl+V 粘贴')
    }
  }, [flashToast, uploadAndPasteImage])

  // Update theme live without recreating terminal or reconnecting WS.
  useEffect(() => {
    if (termRef.current) {
      termRef.current.options.theme = getThemePreset(theme).xterm
    }
  }, [theme])

  // Update font size live across all terminals & refit PTY cleanly.
  useEffect(() => {
    const term = termRef.current
    const fit = fitAddonRef.current
    if (!term || !fit) return
    if (term.options.fontSize !== terminalFontSize) {
      term.options.fontSize = terminalFontSize
      try {
        const shouldStick = pinnedToBottomRef.current
        const dims = fit.proposeDimensions()
        if (dims && dims.cols >= 10 && dims.rows >= 4) {
          term.resize(Math.max(10, dims.cols - 1), dims.rows)
        } else {
          fit.fit()
        }
        if (shouldStick) {
          term.scrollToBottom()
        }
        const ws = wsRef.current
        if (ws && ws.readyState === WebSocket.OPEN && term.cols >= 10 && term.rows >= 4) {
          ws.send(JSON.stringify({ type: 'resize', cols: term.cols, rows: term.rows } satisfies PTYMessage))
        }
      } catch {
        // ignore
      }
    }
  }, [terminalFontSize])

  // Focus xterm when pane becomes active.
  useEffect(() => {
    if (focused && !searchOpen && !ctxMenu) {
      termRef.current?.focus()
    }
  }, [focused, searchOpen, ctxMenu])

  useEffect(() => {
    if (searchOpen) {
      searchInputRef.current?.focus()
      searchInputRef.current?.select()
    }
  }, [searchOpen])

  const autoTriggeredForRef = useRef<string | null>(null)
  const unavailableActionRef = useRef(unavailableAction)
  unavailableActionRef.current = unavailableAction

  // Auto-recover inactive PTY once without forcing an extra user click.
  useEffect(() => {
    if (wsState !== 'unavailable') return
    const act = unavailableActionRef.current
    if (!act?.autoTrigger || act.recovering) return
    const guardKey = `${sessionId}:${reconnectSeq}`
    if (autoTriggeredForRef.current === guardKey) return
    autoTriggeredForRef.current = guardKey
    act.onClick()
  }, [wsState, sessionId, reconnectSeq])

  // Dismiss lightbox preview on Escape.
  useEffect(() => {
    if (!previewImage) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setPreviewImage(null)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [previewImage])

  // Dismiss context menu on outside click or Escape.
  useEffect(() => {
    if (!ctxMenu) return
    const close = () => setCtxMenu(null)
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setCtxMenu(null)
    }
    window.addEventListener('mousedown', close)
    window.addEventListener('keydown', onKey)
    return () => {
      window.removeEventListener('mousedown', close)
      window.removeEventListener('keydown', onKey)
    }
  }, [ctxMenu])

  useEffect(() => {
    const el = containerRef.current
    if (!el) return

    const term = new Terminal({
      fontFamily:
        "'JetBrains Mono', 'Cascadia Mono', 'Cascadia Code', 'Sarasa Mono SC', 'SF Mono', 'PingFang SC', 'Microsoft YaHei UI', 'Noto Sans Mono CJK SC', Menlo, Consolas, monospace",
      fontSize: useAppStore.getState().terminalFontSize,
      fontWeight: '400',
      fontWeightBold: '600',
      lineHeight: 1.32,
      letterSpacing: 0,
      minimumContrastRatio: 1,
      cursorBlink: true,
      cursorStyle: 'bar',
      scrollback: 3000,
      scrollSensitivity: 3,
      fastScrollSensitivity: 8,
      scrollOnUserInput: true,
      customGlyphs: true,
      rescaleOverlappingGlyphs: false,
      allowProposedApi: true,
      macOptionIsMeta: true,
      rightClickSelectsWord: false,
      theme: getThemePreset(theme).xterm,
      linkHandler: {
        activate: (_ev, uri) => {
          openDetectedLinkRef.current(uri)
        },
      },
    })

    const fitAddon = new FitAddon()
    const searchAddon = new SearchAddon()
    const unicode11 = new Unicode11Addon()
    const webLinks = new WebLinksAddon((_event, uri) => {
      if (window.aioDesktop?.openExternal) {
        void window.aioDesktop.openExternal(uri)
      } else {
        window.open(uri, '_blank', 'noopener,noreferrer')
      }
    })

    term.loadAddon(fitAddon)
    term.loadAddon(searchAddon)
    term.loadAddon(unicode11)
    term.loadAddon(webLinks)
    // The URL provider joins soft-wrapped rows and maps the whole URI back to terminal cells.
    term.loadAddon(new WebLinksAddon((_event, uri) => openDetectedLinkRef.current(uri), {
      urlRegex: /file:\/\/[^\s'"<>()]+/i,
    }))
    term.unicode.activeVersion = '11'
    term.open(el)

    // Register bare paths separately because they are not valid URLs.
    const fileLinkDisp = term.registerLinkProvider({
      provideLinks(bufferLineNumber, callback) {
        const line = term.buffer.active.getLine(bufferLineNumber - 1)
        if (!line) {
          callback(undefined)
          return
        }
        const text = line.translateToString(true)
        if (!text) {
          callback(undefined)
          return
        }
        FILE_OR_IMG_LINK_RE.lastIndex = 0
        const links: ILink[] = []
        let m: RegExpExecArray | null
        while ((m = FILE_OR_IMG_LINK_RE.exec(text)) !== null) {
          const matched = m[0]
          // Skip http/https URLs (already handled by WebLinksAddon)
          if (m.index >= 2 && text.slice(Math.max(0, m.index - 8), m.index).includes('://')) {
            continue
          }
          // Compute 1-based terminal cell columns accounting for double-width CJK characters before match
          let startCol = 1
          for (let i = 0; i < m.index; i++) {
            const cp = text.codePointAt(i) ?? 0
            startCol += cp > 0x2e7f ? 2 : 1
            if (cp > 0xffff) i++
          }
          let spanCols = 0
          for (let i = 0; i < matched.length; i++) {
            const cp = matched.codePointAt(i) ?? 0
            spanCols += cp > 0x2e7f ? 2 : 1
            if (cp > 0xffff) i++
          }
          links.push({
            text: matched,
            range: {
              start: { x: startCol, y: bufferLineNumber },
              end: { x: startCol + Math.max(1, spanCols) - 1, y: bufferLineNumber },
            },
            decorations: { pointerCursor: true, underline: true },
            activate: () => {
              openDetectedLinkRef.current(matched)
            },
          })
        }
        callback(links.length > 0 ? links : undefined)
      },
    })
    // Intentionally use xterm's native DOM renderer instead of WebglAddon:
    // DOM rendering preserves OS ClearType / DirectWrite subpixel antialiasing and
    // clean CJK font fallback (Microsoft YaHei UI / PingFang SC) without jagged atlas artifacts.

    // Smart Keyboard Handler (Smart Ctrl+C copy-first, Zoom, Clear, Search, Paste)
    term.attachCustomKeyEventHandler((ev) => {
      if (ev.type !== 'keydown') return true
      const mod = ev.ctrlKey || ev.metaKey
      const key = ev.key.toLowerCase()

      // Smart Ctrl+C: if there is a selection, copy & clear selection instead of sending SIGINT!
      if (mod && !ev.shiftKey && !ev.altKey && key === 'c' && term.hasSelection()) {
        const sel = term.getSelection()
        if (sel) {
          void copyTextReliable(sel).then((ok) => {
            if (ok) flashToast('已复制选区')
          })
          term.clearSelection()
          ev.preventDefault()
          return false
        }
      }

      // Ctrl+Shift+C: explicit copy
      if (ev.ctrlKey && ev.shiftKey && key === 'c') {
        const sel = term.getSelection()
        if (sel) {
          void copyTextReliable(sel).then((ok) => {
            if (ok) flashToast('已复制')
          })
          term.clearSelection()
        }
        ev.preventDefault()
        return false
      }

      // Ctrl+Shift+V: explicit paste (supports both text and screenshot images!)
      if (ev.ctrlKey && ev.shiftKey && key === 'v') {
        ev.preventDefault()
        void handlePasteFromClipboard()
        return false
      }

      // Let browser native Ctrl+V / Cmd+V trigger the DOM `paste` event so we catch images & text once.
      if (mod && !ev.shiftKey && !ev.altKey && key === 'v') {
        return false
      }

      // Font zoom: Ctrl/Cmd + '=' / '-' / '0'
      if (mod && !ev.shiftKey && !ev.altKey && (ev.key === '=' || ev.key === '+')) {
        ev.preventDefault()
        adjustTerminalFontSize(1)
        flashToast(`字号 ${useAppStore.getState().terminalFontSize}px`)
        return false
      }
      if (mod && !ev.shiftKey && !ev.altKey && ev.key === '-') {
        ev.preventDefault()
        adjustTerminalFontSize(-1)
        flashToast(`字号 ${useAppStore.getState().terminalFontSize}px`)
        return false
      }
      if (mod && !ev.shiftKey && !ev.altKey && ev.key === '0') {
        ev.preventDefault()
        resetTerminalFontSize()
        flashToast('字号已重置 14px')
        return false
      }

      // Ctrl+Shift+K: clear scrollback
      if (mod && ev.shiftKey && key === 'k') {
        ev.preventDefault()
        term.clear()
        flashToast('已清屏')
        return false
      }

      // Ctrl+Shift+F: open terminal search
      if (mod && ev.shiftKey && key === 'f') {
        ev.preventDefault()
        onOpenSearchRef.current?.()
        return false
      }

      return true
    })

    termRef.current = term
    fitAddonRef.current = fitAddon
    searchAddonRef.current = searchAddon

    pinnedToBottomRef.current = true
    let suppressScrollSync = false
    let replayingInitial = true

    const syncScrollState = () => {
      if (suppressScrollSync) return
      const buf = term.buffer.active
      const atBottom = buf.baseY === 0 || buf.viewportY >= buf.baseY
      pinnedToBottomRef.current = atBottom
      const nextUp = !atBottom
      if (scrolledUpRef.current !== nextUp) {
        scrolledUpRef.current = nextUp
        setScrolledUp(nextUp)
      }
      if (atBottom) setHasUnreadOutput(false)
    }

    const onWheel = (ev: WheelEvent) => {
      if (ev.deltaY < 0) {
        // Immediately yield scroll control to the user so streaming output never yanks them down.
        pinnedToBottomRef.current = false
        const buf = term.buffer.active
        if (buf.baseY > 0 && !scrolledUpRef.current) {
          scrolledUpRef.current = true
          setScrolledUp(true)
        }
      }
    }
    el.addEventListener('wheel', onWheel, { passive: true, capture: true })

    const viewportEl = el.querySelector('.xterm-viewport') as HTMLElement | null
    const onViewportScroll = () => {
      if (suppressScrollSync || !viewportEl) return
      const distBottom = viewportEl.scrollHeight - viewportEl.scrollTop - viewportEl.clientHeight
      const atBottom = distBottom <= 6
      pinnedToBottomRef.current = atBottom
      const nextUp = !atBottom
      if (scrolledUpRef.current !== nextUp) {
        scrolledUpRef.current = nextUp
        setScrolledUp(nextUp)
      }
      if (atBottom) setHasUnreadOutput(false)
    }
    viewportEl?.addEventListener('scroll', onViewportScroll, { passive: true })

    const pinBottomNow = () => {
      suppressScrollSync = true
      try {
        term.scrollToBottom()
      } finally {
        suppressScrollSync = false
      }
      pinnedToBottomRef.current = true
      setScrolledUp(false)
      setHasUnreadOutput(false)
    }

    const scrollDisp = term.onScroll(syncScrollState)
    const titleDisp = term.onTitleChange((nextTitle) => {
      if (nextTitle.trim()) {
        onTitleChangeRef.current?.(nextTitle.trim())
      }
    })

    let ws: WebSocket | null = null
    let disposed = false
    let openedOnce = false
    let failedAttempts = 0
    let reconnectTimer: number | null = null
    let resizeTimer: number | null = null
    let lastCols = 0
    let lastRows = 0

    const fitSafely = () => {
      const dims = fitAddon.proposeDimensions()
      if (!dims || dims.cols < 10 || dims.rows < 4) {
        fitAddon.fit()
        return
      }
      // Leave 1 safety column so right-most glyphs never clip behind Chromium's overlay/custom scrollbar.
      const safeCols = Math.max(10, dims.cols - 1)
      if (term.cols !== safeCols || term.rows !== dims.rows) {
        term.resize(safeCols, dims.rows)
      }
    }

    const sendResize = (force = false) => {
      if (disposed) return
      const shouldStick = pinnedToBottomRef.current || replayingInitial
      suppressScrollSync = true
      try {
        fitSafely()
        if (shouldStick) {
          term.scrollToBottom()
        }
      } catch {
        suppressScrollSync = false
        return
      }
      suppressScrollSync = false
      if (shouldStick) {
        requestAnimationFrame(() => {
          if (!disposed && pinnedToBottomRef.current) {
            pinBottomNow()
          }
        })
      }
      const cols = term.cols
      const rows = term.rows
      if (cols < 10 || rows < 4) return
      if (!force && cols === lastCols && rows === lastRows) return
      lastCols = cols
      lastRows = rows
      if (ws && ws.readyState === WebSocket.OPEN) {
        const msg: PTYMessage = { type: 'resize', cols, rows }
        ws.send(JSON.stringify(msg))
      }
    }

    const connect = () => {
      if (disposed) return
      setWsState('connecting')
      replayingInitial = true
      const sock = new WebSocket(client.ptyWSURL(sessionId, term.cols, term.rows))
      ws = sock
      wsRef.current = sock

      sock.onopen = () => {
        if (disposed) return
        openedOnce = true
        failedAttempts = 0
        setWsState('open')
        sendResize(false)
      }

      sock.onmessage = (ev) => {
        if (disposed) return
        try {
          const msg = JSON.parse(String(ev.data)) as PTYMessage
          if (msg.type === 'raw' && msg.data) {
            const wasInitial = replayingInitial
            if (wasInitial) {
              suppressScrollSync = true
            }
            term.write(base64ToBytes(msg.data), () => {
              if (disposed) return
              if (wasInitial && replayingInitial) {
                replayingInitial = false
                if (view.scrollOffset > 0) {
                  term.scrollToLine(Math.max(0, term.buffer.active.baseY - view.scrollOffset))
                  view.scrollOffset = 0
                  suppressScrollSync = false
                  syncScrollState()
                  return
                }
                pinBottomNow()
                requestAnimationFrame(() => {
                  if (!disposed && pinnedToBottomRef.current) {
                    pinBottomNow()
                  }
                })
                return
              }
              // Never yank viewport back to bottom on live frames: xterm natively auto-scrolls
              // when at bottom and stays rock-steady when the user scrolls up to read history!
              if (!pinnedToBottomRef.current) {
                setHasUnreadOutput(true)
              }
            })
          } else if (msg.type === 'closed') {
            setWsState('closed')
            term.write('\r\n\x1b[2m[会话已结束]\x1b[0m\r\n')
          }
        } catch {
          // ignore malformed WS frame
        }
      }

      sock.onclose = () => {
        if (disposed) return
        setWsState((prev) => {
          if (prev === 'closed') return prev
          if (!openedOnce) {
            failedAttempts += 1
            if (failedAttempts >= 2) {
              return 'unavailable'
            }
            reconnectTimer = window.setTimeout(connect, 350)
            return 'connecting'
          }
          reconnectTimer = window.setTimeout(connect, 1400)
          return 'connecting'
        })
      }

      sock.onerror = () => {
        sock.close()
      }
    }

    const dataDisposable = term.onData((data) => {
      if (ws && ws.readyState === WebSocket.OPEN) {
        const msg: PTYMessage = { type: 'input', data: stringToBase64(data) }
        ws.send(JSON.stringify(msg))
      }
    })

    const ro = new ResizeObserver(() => {
      if (resizeTimer !== null) window.clearTimeout(resizeTimer)
      resizeTimer = window.setTimeout(() => sendResize(false), 45)
    })
    ro.observe(el)

    // Initial fit & connect
    requestAnimationFrame(() => {
      sendResize(true)
      connect()
      if (!disposed && focused && !searchOpen) term.focus()
    })

    return () => {
      disposed = true
      if (!replayingInitial) {
        const { baseY, viewportY } = term.buffer.active
        view.scrollOffset = Math.max(0, baseY - viewportY)
      }
      if (reconnectTimer !== null) window.clearTimeout(reconnectTimer)
      if (resizeTimer !== null) window.clearTimeout(resizeTimer)
      ro.disconnect()
      el.removeEventListener('wheel', onWheel, { capture: true })
      viewportEl?.removeEventListener('scroll', onViewportScroll)
      fileLinkDisp.dispose()
      scrollDisp.dispose()
      titleDisp.dispose()
      dataDisposable.dispose()
      ws?.close()
      wsRef.current = null
      term.dispose()
      termRef.current = null
      fitAddonRef.current = null
      searchAddonRef.current = null
    }
    // Re-open only when client, sessionId, or manual retry changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, sessionId, reconnectSeq, view])

  const findNext = (backward = false) => {
    if (!query.trim()) return
    const opts = { caseSensitive, regex: useRegex }
    if (backward) {
      searchAddonRef.current?.findPrevious(query, opts)
    } else {
      searchAddonRef.current?.findNext(query, opts)
    }
  }

  // Handle DOM paste: intercept clipboard screenshots cleanly (let xterm handle plain text!).
  const handleDOMPaste = (e: React.ClipboardEvent<HTMLDivElement>) => {
    const items = e.clipboardData?.items
    if (!items) return
    for (let i = 0; i < items.length; i++) {
      const it = items[i]
      if (it.type.startsWith('image/')) {
        const file = it.getAsFile()
        if (file) {
          e.preventDefault()
          e.stopPropagation()
          void uploadAndPasteImage(file)
          return
        }
      }
    }
  }

  // Handle Drag & Drop of images or local files into terminal
  const handleDrop = (e: React.DragEvent<HTMLDivElement>) => {
    e.preventDefault()
    setDragOver(false)
    const files = Array.from(e.dataTransfer?.files ?? [])
    if (files.length === 0) return
    for (const f of files) {
      const electronPath = (f as File & { path?: string }).path
      if (electronPath) {
        sendRawInput(shellQuoteIfNeeded(electronPath) + ' ')
        flashToast('已插入文件路径')
      } else if (f.type.startsWith('image/')) {
        void uploadAndPasteImage(f)
      } else {
        sendRawInput(shellQuoteIfNeeded(f.name) + ' ')
      }
    }
    termRef.current?.focus()
  }

  const handleContextMenu = (e: React.MouseEvent<HTMLDivElement>) => {
    e.preventDefault()
    onFocus?.()
    const menuW = 188
    const menuH = 260
    const x = Math.min(e.clientX, window.innerWidth - menuW - 8)
    const y = Math.min(e.clientY, window.innerHeight - menuH - 8)
    setCtxMenu({ x: Math.max(8, x), y: Math.max(8, y) })
  }

  const hasSel = Boolean(termRef.current?.hasSelection())

  return (
    <div
      className="relative flex h-full w-full flex-col overflow-hidden"
      style={{ backgroundColor: getThemePreset(theme).xterm.background }}
      onMouseDown={() => onFocus?.()}
      onPasteCapture={handleDOMPaste}
      onContextMenu={handleContextMenu}
      onDragOver={(e) => {
        e.preventDefault()
        if (!dragOver) setDragOver(true)
      }}
      onDragLeave={() => setDragOver(false)}
      onDrop={handleDrop}
    >
      <div className="relative min-h-0 flex-1 overflow-hidden p-2">
        <div ref={containerRef} className="h-full w-full overflow-hidden" />
      </div>

      {/* Full-Size Image Lightbox Preview Modal (triggered by clicking any image path in terminal) */}
      {previewImage && (
        <div
          className="fixed inset-0 z-50 flex flex-col items-center justify-center bg-black/80 p-6 backdrop-blur-xs"
          onClick={() => setPreviewImage(null)}
        >
          <div
            className="aio-modal flex max-h-[90vh] max-w-[92vw] flex-col overflow-hidden rounded-xl"
            onClick={(e) => e.stopPropagation()}
          >
            <div
              className="flex items-center justify-between gap-4 border-b px-4 py-2.5 text-xs"
              style={{
                backgroundColor: 'var(--bg-chrome)',
                borderColor: 'var(--border-subtle)',
              }}
            >
              <div className="flex min-w-0 items-center gap-2">
                <span className="truncate font-medium" style={{ color: 'var(--text-primary)' }}>
                  {previewImage.name}
                </span>
                <span className="hidden truncate font-mono text-[11px] sm:inline" style={{ color: 'var(--text-muted)' }}>
                  {previewImage.path}
                </span>
              </div>
              <div className="flex shrink-0 items-center gap-1.5">
                <button
                  type="button"
                  onClick={() => setPreviewImage(null)}
                  className="rounded-md p-1 transition-colors hover:bg-[var(--bg-hover)]"
                  style={{ color: 'var(--text-secondary)' }}
                  title="关闭预览 (Esc)"
                >
                  <X className="h-4 w-4" />
                </button>
              </div>
            </div>
            <div
              className="flex min-h-0 flex-1 items-center justify-center overflow-auto p-4"
              style={{ backgroundColor: 'var(--bg-canvas)' }}
            >
              <img
                src={previewImage.previewUrl}
                alt={previewImage.name}
                className="max-h-[76vh] max-w-[86vw] rounded-md object-contain"
              />
            </div>
          </div>
        </div>
      )}

      {/* Quick File Preview Modal when clicking file paths / OSC 8 links in terminal */}
      {previewFile && (
        <Suspense fallback={null}>
          <FilePreviewModal
            client={client}
            target={previewFile}
            onClose={() => setPreviewFile(null)}
          />
        </Suspense>
      )}

      {/* Drag & Drop Image/File Overlay */}
      {dragOver && (
        <div
          className="pointer-events-none absolute inset-2 z-20 flex flex-col items-center justify-center gap-1.5 rounded-lg border-2 border-dashed backdrop-blur-xs"
          style={{
            borderColor: 'var(--accent)',
            backgroundColor: 'rgba(10, 11, 13, 0.72)',
            color: 'var(--text-primary)',
          }}
        >
          <ImagePlus className="h-6 w-6" style={{ color: 'var(--accent)' }} />
          <span className="text-xs font-medium">松手将截图或文件路径贴入终端</span>
        </div>
      )}

      {/* Subtle Floating Toast (Copy / Paste Image / Font Zoom) */}
      {toast && (
        <div
          className="pointer-events-none absolute bottom-3 left-1/2 z-20 -translate-x-1/2 rounded-full border px-3 py-1 text-[11px] font-medium shadow-lg backdrop-blur-xs"
          style={{
            backgroundColor: 'var(--bg-elevated)',
            borderColor: 'var(--accent-border)',
            color: 'var(--text-primary)',
          }}
        >
          {toast}
        </div>
      )}

      {/* Scroll-to-Bottom Pill when reading history */}
      {scrolledUp && wsState === 'open' && (
        <button
          type="button"
          onClick={() => {
            pinnedToBottomRef.current = true
            termRef.current?.scrollToBottom()
            setScrolledUp(false)
            setHasUnreadOutput(false)
            termRef.current?.focus()
          }}
          className="absolute bottom-3 right-3 z-20 flex items-center gap-1.5 rounded-full border px-2.5 py-1 text-[11px] font-medium shadow-lg transition-transform hover:scale-[1.03]"
          style={{
            backgroundColor: 'var(--bg-elevated)',
            borderColor: hasUnreadOutput ? 'var(--accent-border)' : 'var(--border-strong)',
            color: 'var(--text-primary)',
          }}
          title="回到底部最新输出"
        >
          {hasUnreadOutput && <span className="h-1.5 w-1.5 animate-pulse rounded-full bg-emerald-400" />}
          <ArrowDown className="h-3 w-3" style={{ color: 'var(--accent)' }} />
          <span>回到底部</span>
        </button>
      )}

      {wsState === 'connecting' && (
        <div
          className="pointer-events-none absolute right-3 top-2 rounded-md border px-2 py-0.5 text-[11px]"
          style={{
            backgroundColor: 'var(--bg-elevated)',
            borderColor: 'var(--border-subtle)',
            color: 'var(--text-secondary)',
          }}
        >
          正在连接终端流…
        </div>
      )}

      {wsState === 'unavailable' && (
        <div
          className="absolute inset-0 z-10 flex flex-col items-center justify-center gap-3 p-6 text-center backdrop-blur-xs"
          style={{ backgroundColor: 'var(--bg-canvas)' }}
        >
          {unavailableAction?.recovering ? (
            <>
              <span className="h-2.5 w-2.5 animate-pulse rounded-full bg-emerald-400" />
              <p className="text-sm font-medium" style={{ color: 'var(--text-primary)' }}>
                正在自动恢复原对话会话…
              </p>
              <p className="max-w-md text-xs" style={{ color: 'var(--text-secondary)' }}>
                正在当前守护进程中重新挂载该 Agent，完成后将自动接入终端。
              </p>
            </>
          ) : (
            <>
              <p className="text-sm font-medium" style={{ color: 'var(--text-primary)' }}>
                当前会话未在运行（PTY 未激活）
              </p>
              <p className="max-w-md text-xs" style={{ color: 'var(--text-secondary)' }}>
                该历史会话已停止，或正运行在另一个旧的 Daemon 进程中。你可以直接在此处恢复原对话，或重试连接。
              </p>
              <div className="flex items-center gap-2">
                {unavailableAction && (
                  <button
                    type="button"
                    onClick={unavailableAction.onClick}
                    className="aio-btn-primary rounded-lg px-3.5 py-1.5 text-xs"
                  >
                    {unavailableAction.label}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => setReconnectSeq((n) => n + 1)}
                  className="rounded-lg border px-3.5 py-1.5 text-xs transition hover:bg-[var(--bg-hover)]"
                  style={{ borderColor: 'var(--border-strong)', color: 'var(--text-secondary)' }}
                >
                  重试连接
                </button>
              </div>
            </>
          )}
        </div>
      )}

      {/* Upgraded Terminal Search Bar (Case-sensitive + Regex) */}
      {searchOpen && (
        <div
          className="absolute right-3 top-2 z-20 flex items-center gap-1 rounded-lg border px-2 py-1 shadow-xl"
          style={{
            backgroundColor: 'var(--bg-panel)',
            borderColor: 'var(--border-strong)',
          }}
          onMouseDown={(e) => e.stopPropagation()}
        >
          <Search className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--text-muted)' }} />
          <input
            ref={searchInputRef}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value)
              if (e.target.value) {
                searchAddonRef.current?.findNext(e.target.value, { caseSensitive, regex: useRegex })
              }
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                e.preventDefault()
                findNext(e.shiftKey)
              } else if (e.key === 'Escape') {
                e.preventDefault()
                onCloseSearch()
              }
            }}
            placeholder="搜索终端输出…"
            className="w-44 bg-transparent text-xs outline-none"
            style={{ color: 'var(--text-primary)' }}
          />
          <button
            type="button"
            onClick={() => setCaseSensitive((v) => !v)}
            className="rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold transition"
            style={{
              backgroundColor: caseSensitive ? 'var(--accent-soft)' : 'transparent',
              color: caseSensitive ? 'var(--accent)' : 'var(--text-muted)',
            }}
            title="区分大小写"
          >
            Aa
          </button>
          <button
            type="button"
            onClick={() => setUseRegex((v) => !v)}
            className="rounded px-1.5 py-0.5 font-mono text-[10px] font-semibold transition"
            style={{
              backgroundColor: useRegex ? 'var(--accent-soft)' : 'transparent',
              color: useRegex ? 'var(--accent)' : 'var(--text-muted)',
            }}
            title="正则表达式"
          >
            .*
          </button>
          <button
            type="button"
            onClick={() => findNext(true)}
            className="rounded p-1 hover:bg-white/10"
            title="上一个 (Shift+Enter)"
          >
            <ChevronUp className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={() => findNext(false)}
            className="rounded p-1 hover:bg-white/10"
            title="下一个 (Enter)"
          >
            <ChevronDown className="h-3.5 w-3.5" />
          </button>
          <button
            type="button"
            onClick={onCloseSearch}
            className="rounded p-1 hover:bg-white/10"
            title="关闭搜索 (Esc)"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      {/* Context Menu */}
      {ctxMenu && (
        <div
          className="aio-modal fixed z-50 w-48 overflow-hidden rounded-lg p-1 text-xs"
          style={{ left: ctxMenu.x, top: ctxMenu.y }}
          onMouseDown={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            disabled={!hasSel}
            onClick={() => {
              const sel = termRef.current?.getSelection() ?? ''
              if (sel) {
                void copyTextReliable(sel).then((ok) => {
                  if (ok) flashToast('已复制')
                })
                termRef.current?.clearSelection()
              }
              setCtxMenu(null)
            }}
            className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left transition hover:bg-[var(--bg-hover)] disabled:opacity-40"
            style={{ color: 'var(--text-primary)' }}
          >
            <span className="flex items-center gap-2">
              <Copy className="h-3.5 w-3.5" />
              复制选中
            </span>
            <span className="font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
              Ctrl+C
            </span>
          </button>
          <button
            type="button"
            onClick={() => {
              setCtxMenu(null)
              void handlePasteFromClipboard()
            }}
            className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left transition hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-primary)' }}
          >
            <span className="flex items-center gap-2">
              <ClipboardPaste className="h-3.5 w-3.5" />
              粘贴（文本 / 截图）
            </span>
            <span className="font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
              Ctrl+V
            </span>
          </button>
          <button
            type="button"
            onClick={() => {
              termRef.current?.selectAll()
              setCtxMenu(null)
            }}
            className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left transition hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
          >
            <span>全选缓冲区</span>
          </button>
          <div className="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
          {onOpenSearch && (
            <button
              type="button"
              onClick={() => {
                setCtxMenu(null)
                onOpenSearch()
              }}
              className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left transition hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-secondary)' }}
            >
              <span className="flex items-center gap-2">
                <Search className="h-3.5 w-3.5" />
                搜索输出
              </span>
              <span className="font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
                ⇧⌘F
              </span>
            </button>
          )}
          <button
            type="button"
            onClick={() => {
              termRef.current?.clear()
              setCtxMenu(null)
              flashToast('已清屏')
            }}
            className="flex w-full items-center justify-between rounded-md px-2.5 py-1.5 text-left transition hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
          >
            <span className="flex items-center gap-2">
              <Eraser className="h-3.5 w-3.5" />
              清空屏幕
            </span>
            <span className="font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
              ⇧⌘K
            </span>
          </button>
          {(onSplitRight || onSplitDown) && (
            <>
              <div className="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
              {onSplitRight && (
                <button
                  type="button"
                  onClick={() => {
                    setCtxMenu(null)
                    onSplitRight()
                  }}
                  className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left transition hover:bg-[var(--bg-hover)]"
                  style={{ color: 'var(--text-secondary)' }}
                >
                  <Columns2 className="h-3.5 w-3.5" />
                  向右分屏
                </button>
              )}
              {onSplitDown && (
                <button
                  type="button"
                  onClick={() => {
                    setCtxMenu(null)
                    onSplitDown()
                  }}
                  className="flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left transition hover:bg-[var(--bg-hover)]"
                  style={{ color: 'var(--text-secondary)' }}
                >
                  <Rows2 className="h-3.5 w-3.5" />
                  向下分屏
                </button>
              )}
            </>
          )}
          <div className="my-1 border-t" style={{ borderColor: 'var(--border-subtle)' }} />
          <div className="flex items-center justify-between px-2.5 py-1 text-[11px]" style={{ color: 'var(--text-muted)' }}>
            <span>字号 {terminalFontSize}px</span>
            <div className="flex items-center gap-1">
              <button
                type="button"
                onClick={() => adjustTerminalFontSize(-1)}
                className="rounded border px-1.5 py-0.5 hover:bg-[var(--bg-hover)]"
                style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-primary)' }}
              >
                -
              </button>
              <button
                type="button"
                onClick={() => resetTerminalFontSize()}
                className="rounded border px-1.5 py-0.5 hover:bg-[var(--bg-hover)]"
                style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
              >
                13
              </button>
              <button
                type="button"
                onClick={() => adjustTerminalFontSize(1)}
                className="rounded border px-1.5 py-0.5 hover:bg-[var(--bg-hover)]"
                style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-primary)' }}
              >
                +
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  )
}
