import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { Popover, PopoverButton, PopoverPanel } from '@headlessui/react'
import hljs from '../utils/hljs'
import { ArrowLeft, Check, ChevronRight, ListTree, Copy, FileCode2, FileQuestion, FileText, Folder, FolderOpen, Image as ImageIcon, Loader2, RefreshCw, X } from 'lucide-react'
import type { DaemonClient } from '../services/daemon'
import { resolveContextFromState, useAppStore } from '../stores/appStore'
import type { FilePreviewTarget, FSPreview, FSTreeEntry, GitFileDiffContent } from '../types'
import { hasDirectorySuffix, isAbsolutePath } from '../utils/previewPath'
import { FormattedMarkdown } from './FormattedMarkdown'
import { ImagePreview, isImagePath } from './ImagePreview'

interface FilePreviewModalProps {
  client: DaemonClient
  target: FilePreviewTarget
  onClose: () => void
}

interface PreviewVisit {
  target: FilePreviewTarget
  scrollTop?: number
  selected?: string
  mode?: 'preview' | 'source' | 'diff'
}

// A target lives as long as its panel is open. Closing or replacing it releases its history.
const savedPreviews = new WeakMap<FilePreviewTarget, { trail: PreviewVisit[]; tocOpen: boolean }>()

interface DiffLine {
  kind: 'same' | 'add' | 'del'
  oldNo?: number
  newNo?: number
  text: string
}

interface TocHeading {
  index: number
  level: 1 | 2 | 3
  text: string
  el: HTMLElement
}

const EXT_TO_LANG: Record<string, string> = {
  ts: 'typescript',
  tsx: 'typescript',
  js: 'javascript',
  jsx: 'javascript',
  mjs: 'javascript',
  cjs: 'javascript',
  go: 'go',
  py: 'python',
  rs: 'rust',
  java: 'java',
  kt: 'kotlin',
  sql: 'sql',
  json: 'json',
  yaml: 'yaml',
  yml: 'yaml',
  toml: 'ini',
  sh: 'bash',
  bash: 'bash',
  zsh: 'bash',
  css: 'css',
  scss: 'scss',
  html: 'xml',
  xml: 'xml',
  md: 'markdown',
  dockerfile: 'dockerfile',
  c: 'c',
  h: 'c',
  cpp: 'cpp',
  cc: 'cpp',
}

function previewError(error: unknown) {
  const message = error instanceof Error ? error.message : String(error)
  if (/no such file|cannot find|not found|not a directory/i.test(message)) return '找不到文件或目录，请检查路径。'
  if (/denied|permission|forbidden/i.test(message)) return '当前没有权限访问这个路径。'
  if (/escapes workspace root/i.test(message)) return '链接超出了当前工作目录，请使用完整的文件路径。'
  if (/failed to fetch|networkerror|load failed/i.test(message)) return '无法连接到本地服务，请检查连接后重试。'
  return '暂时无法读取，请检查路径和访问权限后重试。'
}

function detectLanguage(path: string): string | null {
  const base = (path.split('/').pop() || '').toLowerCase()
  if (base === 'dockerfile') return 'dockerfile'
  if (base === 'makefile') return 'makefile'
  const dot = base.lastIndexOf('.')
  if (dot < 0) return null
  return EXT_TO_LANG[base.slice(dot + 1)] ?? null
}

function highlightCodeLine(text: string, lang: string | null): string | null {
  if (!text) return null
  try {
    if (lang && hljs.getLanguage(lang)) {
      return hljs.highlight(text, { language: lang, ignoreIllegals: true }).value
    }
  } catch {
    // fall back to plain text
  }
  return null
}

function computeLineDiff(originalText: string, modifiedText: string): {
  lines: DiffLine[]
  added: number
  removed: number
} {
  const a = originalText === '' ? [] : originalText.replace(/\r\n/g, '\n').split('\n')
  const b = modifiedText === '' ? [] : modifiedText.replace(/\r\n/g, '\n').split('\n')
  if (a.length * b.length > 2_500_000) {
    const out: DiffLine[] = []
    a.forEach((t, i) => out.push({ kind: 'del', oldNo: i + 1, text: t }))
    b.forEach((t, i) => out.push({ kind: 'add', newNo: i + 1, text: t }))
    return { lines: out, added: b.length, removed: a.length }
  }
  const n = a.length
  const m = b.length
  const dp = new Int32Array((n + 1) * (m + 1))
  const stride = m + 1
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      if (a[i] === b[j]) {
        dp[i * stride + j] = dp[(i + 1) * stride + (j + 1)] + 1
      } else {
        const down = dp[(i + 1) * stride + j]
        const right = dp[i * stride + (j + 1)]
        dp[i * stride + j] = down >= right ? down : right
      }
    }
  }

  const out: DiffLine[] = []
  let i = 0
  let j = 0
  let added = 0
  let removed = 0
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      out.push({ kind: 'same', oldNo: i + 1, newNo: j + 1, text: b[j] })
      i++
      j++
    } else if (dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)]) {
      out.push({ kind: 'del', oldNo: i + 1, text: a[i] })
      removed++
      i++
    } else {
      out.push({ kind: 'add', newNo: j + 1, text: b[j] })
      added++
      j++
    }
  }
  while (i < n) {
    out.push({ kind: 'del', oldNo: i + 1, text: a[i] })
    removed++
    i++
  }
  while (j < m) {
    out.push({ kind: 'add', newNo: j + 1, text: b[j] })
    added++
    j++
  }
  return { lines: out, added, removed }
}

function DocumentOutline({ headings, current, onJump }: {
  headings: TocHeading[]
  current: number
  onJump: (heading: TocHeading, index: number) => void
}) {
  const list = useRef<HTMLElement>(null)
  useEffect(() => {
    const nav = list.current
    const item = nav?.querySelector<HTMLElement>('[aria-current]')
    if (!nav || !item) return
    const top = item.getBoundingClientRect().top - nav.getBoundingClientRect().top
    if (top < 0) nav.scrollTop += top - 12
    else if (top + item.offsetHeight > nav.clientHeight) nav.scrollTop += top + item.offsetHeight - nav.clientHeight + 12
  }, [current])
  const firstLevel = headings.reduce<number>((min, h) => Math.min(min, h.level), 3)
  const hasTitle = headings[0].level === 1 && headings.slice(1).every((h) => h.level !== 1)
  return (
    <nav className="aio-outline" aria-label="文档目录" ref={list}>
      <div className="aio-outline-label">文档目录</div>
      <div className="aio-outline-track">
        {headings.map((h, idx) => (
          <button key={h.index} type="button" title={h.text}
            aria-current={idx === current ? 'location' : undefined}
            style={{ paddingLeft: 13 + Math.max(0, h.level - firstLevel - (hasTitle ? 1 : 0)) * 13 }}
            onClick={() => onJump(h, idx)}>
            {idx === 0 && hasTitle ? '概览' : h.text}
          </button>
        ))}
      </div>
    </nav>
  )
}

function fileSize(bytes: number) {
  if (bytes < 1024) return `${bytes} B`
  if (bytes < 1024 ** 2) return `${+(bytes / 1024).toFixed(1)} KB`
  return `${+(bytes / 1024 ** 2).toFixed(1)} MB`
}

function DirectoryListing({ entries, onOpen }: {
  entries: FSTreeEntry[]
  onOpen: (entry: FSTreeEntry) => void
}) {
  if (!entries.length) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 text-[var(--text-muted)]" role="status">
        <FolderOpen className="size-7" strokeWidth={1.5} />
        此目录下没有可显示的内容
      </div>
    )
  }
  return (
    <div className="mx-auto max-w-[780px] px-3 py-2">
      <div className="mx-2.5 mb-1 flex items-center justify-between border-b border-[var(--border-subtle)] py-2 text-xs text-[var(--text-muted)]">
        <span>名称</span>
        <span>{entries.length} 项</span>
      </div>
      <ul aria-label="目录内容">
        {entries.map((entry) => {
          const Icon = entry.is_dir ? Folder : isImagePath(entry.name) ? ImageIcon : detectLanguage(entry.name) ? FileCode2 : FileText
          return (
            <li key={entry.path}>
              <button type="button" data-entry={entry.path} title={entry.name}
                className="flex min-h-10 w-full items-center gap-2.5 rounded-lg px-2.5 text-left hover:bg-[var(--bg-hover)] focus-visible:outline-2 focus-visible:outline-[var(--accent-border)]"
                onClick={() => onOpen(entry)}>
                <Icon className={entry.is_dir ? 'size-4 shrink-0 fill-[var(--accent-soft)] text-[var(--accent)]' : 'size-4 shrink-0 text-[var(--text-secondary)]'} />
                <span className="min-w-0 flex-1 truncate text-[var(--text-primary)]">{entry.name}</span>
                {entry.is_dir ? (
                  <ChevronRight className="size-3.5 shrink-0 text-[var(--text-muted)]" />
                ) : (
                  <span className="shrink-0 text-xs tabular-nums text-[var(--text-muted)]">{fileSize(entry.size ?? 0)}</span>
                )}
              </button>
            </li>
          )
        })}
      </ul>
    </div>
  )
}

export function FilePreviewModal({ client, target, onClose }: FilePreviewModalProps) {
  const scrollBodyRef = useRef<HTMLDivElement | null>(null)
  // A fresh click in chat or the terminal starts a new trail, even for the same path.
  const [visits, setVisits] = useState<PreviewVisit[]>(() => savedPreviews.get(target)?.trail ?? [])
  const trail = useMemo<PreviewVisit[]>(() => visits[0]?.target === target ? visits : [{ target }], [visits, target])
  const current = trail[trail.length - 1]
  const { path, rootDir = '', line, endLine, title, inlineContent } = current.target
  const openPath = useCallback((next: FilePreviewTarget, selected?: string) => {
    const previous = { target: current.target, scrollTop: scrollBodyRef.current?.scrollTop, selected }
    setVisits([...trail.slice(0, -1), previous, { target: next }])
  }, [current, trail])

  const projects = useAppStore((s) => s.projects)
  const workspaceRoot = useAppStore((s) => {
    const ctx = resolveContextFromState(s.activeContextId, s.projects, s.tasks, s.runs, s.selectedRunByTask)
    // Free chat has a working directory even though it has no project in the sidebar.
    return ctx.rootDir || (ctx.taskId && s.tasks.find((task) => task.id === ctx.taskId)?.worktree_path) || ''
  })
  const isImage = isImagePath(path) && !line
  const [preview, setPreview] = useState<FSPreview | null>(null)
  const file = preview && 'content' in preview ? preview : null
  const entries = preview && 'entries' in preview ? preview.entries : null
  const isMarkdown = !isImage && (/\.(md|markdown|mdx)$/i.test(path) || inlineContent !== undefined)
  const [diffData, setDiffData] = useState<GitFileDiffContent | null>(null)
  const [viewMode, setViewMode] = useState<'preview' | 'source' | 'diff'>(
    current.mode === 'source' ? 'source' : isMarkdown && !line ? 'preview' : 'source',
  )
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [retry, setRetry] = useState(0)
  const [copiedContent, setCopiedContent] = useState(false)
  const [copiedPath, setCopiedPath] = useState(false)

  const panelRef = useRef<HTMLElement>(null)
  const [wide, setWide] = useState(false)
  useEffect(() => {
    const panel = panelRef.current
    if (!panel) return
    const observer = new ResizeObserver(([entry]) => setWide(entry.contentRect.width >= 720))
    observer.observe(panel)
    return () => observer.disconnect()
  }, [])
  const [tocOpen, setTocOpen] = useState(() => savedPreviews.get(target)?.tocOpen ?? true)
  const [headings, setHeadings] = useState<TocHeading[]>([])
  const [activeHeadingIdx, setActiveHeadingIdx] = useState(0)

  const endTarget = useRef<number | null>(null)
  const targetLineRef = useRef<HTMLDivElement | null>(null)
  const mdContainerRef = useRef<HTMLDivElement | null>(null)

  const absolute = isAbsolutePath(path)

  const { effectiveRoot, relPath } = useMemo(() => {
    const cleanPath = path.replace(/\\/g, '/')
    const candidates = [
      rootDir,
      workspaceRoot,
      ...projects.map((p) => p.repo_path),
    ]
      .filter(Boolean)
      .map((r) => r.replace(/\\/g, '/').replace(/\/+$/, ''))
      .sort((a, b) => b.length - a.length)

    if (absolute) {
      for (const root of candidates) {
        if (cleanPath.startsWith(root + '/')) {
          return { effectiveRoot: root, relPath: cleanPath.slice(root.length + 1) }
        }
      }
      return { effectiveRoot: rootDir || workspaceRoot, relPath: '' }
    }
    return { effectiveRoot: rootDir || workspaceRoot, relPath: cleanPath }
  }, [path, rootDir, workspaceRoot, projects, absolute])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return
      if (e.target instanceof Element && e.target.closest('[role=dialog], [role=menu], .aio-modal, .aio-outline-popup')) return
      onClose()
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onClose])

  useEffect(() => {
    let cancelled = false
    setError(null)
    setDiffData(null)
    setViewMode(current.mode === 'source' ? 'source' : isMarkdown && !line ? 'preview' : 'source')
    setActiveHeadingIdx(0)
    endTarget.current = null
    if (scrollBodyRef.current) scrollBodyRef.current.scrollTop = 0
    setPreview(null)

    if (isImage) {
      setLoading(false)
      return
    }

    if (inlineContent !== undefined) {
      setPreview({
        path,
        content: inlineContent,
        language: detectLanguage(path) || 'markdown',
        binary: false,
        size: inlineContent.length,
      })
      setLoading(false)
      return () => {
        cancelled = true
      }
    }

    if (!absolute && !effectiveRoot) {
      setError('这个链接缺少工作目录，请使用完整的文件路径。')
      setLoading(false)
      return
    }

    setLoading(true)
    const load = async () => {
      try {
        const data = await client.readFSPreview(effectiveRoot, absolute ? path : relPath)
        if (cancelled) return
        setLoading(false)
        if ('entries' in data) {
          setPreview(data)
          return
        }
        if (data.too_large) {
          setError('文件超过 2 MB，暂不支持在线预览。')
          return
        }
        setPreview(data)
        if (data.binary) return
      } catch (err) {
        if (!cancelled) {
          setError(previewError(err))
          setLoading(false)
        }
        return
      }

      if (effectiveRoot && relPath) {
        try {
          const d = await client.gitFileDiff(effectiveRoot, relPath, false)
          if (!cancelled && d && d.original !== d.modified) {
            setDiffData(d)
            if (current.mode === 'diff') setViewMode('diff')
          }
        } catch {
          // ignore if file is outside git repo or clean
        }
      }
    }
    void load()
    return () => {
      cancelled = true
    }
  }, [client, current, path, effectiveRoot, relPath, absolute, inlineContent, isImage, isMarkdown, line, retry])

  useLayoutEffect(() => {
    const body = scrollBodyRef.current
    return () => {
      const last = body && preview && !loading
        ? { target: current.target, scrollTop: body.scrollTop, mode: viewMode }
        : current
      savedPreviews.set(target, { trail: [...trail.slice(0, -1), last], tocOpen })
    }
  }, [target, trail, current, tocOpen, preview, loading, viewMode])

  const restoredDiff = current.mode === 'diff' && diffData !== null
  useLayoutEffect(() => {
    const body = scrollBodyRef.current
    if (!body || !preview || current.scrollTop === undefined) return
    body.scrollTop = current.scrollTop
    if (current.selected) {
      body.querySelector<HTMLElement>(`[data-entry="${CSS.escape(current.selected)}"]`)?.focus({ preventScroll: true })
    }
  }, [current, preview, restoredDiff])

  useEffect(() => {
    if (current.scrollTop === undefined && !loading && viewMode === 'source' && line && targetLineRef.current) {
      targetLineRef.current.scrollIntoView({ block: 'center' })
    }
  }, [current, loading, line, file, viewMode])

  // Extract live DOM headings for Markdown Table of Contents (exact 1:1 with rendered DOM)
  useEffect(() => {
    if (loading || viewMode !== 'preview' || !file || file.binary) {
      setHeadings([])
      return
    }
    const raf = requestAnimationFrame(() => {
      const container = mdContainerRef.current
      if (!container) return
      const nodes = Array.from(container.querySelectorAll<HTMLElement>('h1, h2, h3'))
      const extracted: TocHeading[] = nodes
        .map((el, index) => {
          const tag = el.tagName.toUpperCase()
          const level: 1 | 2 | 3 = tag === 'H1' ? 1 : tag === 'H2' ? 2 : 3
          return {
            index,
            level,
            text: (el.textContent || '').trim(),
            el,
          }
        })
        .filter((h) => h.text.length > 0)
      setHeadings(extracted)
      setActiveHeadingIdx(0)
    })
    return () => cancelAnimationFrame(raf)
  }, [loading, viewMode, file])

  const handleBodyScroll = useCallback(() => {
    const scroller = scrollBodyRef.current
    if (!scroller || headings.length < 2) return
    const threshold = scroller.getBoundingClientRect().top + 54
    let lo = 0
    let hi = headings.length
    while (lo < hi) {
      const mid = (lo + hi) >> 1
      if (headings[mid].el.getBoundingClientRect().top <= threshold) lo = mid + 1
      else hi = mid
    }
    const atEnd = scroller.scrollTop > 0 && scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop < 2
    setActiveHeadingIdx(atEnd ? endTarget.current ?? headings.length - 1 : Math.max(0, lo - 1))
    if (atEnd) endTarget.current = null
  }, [headings])

  const jumpToHeading = (h: TocHeading, idx: number) => {
    const scroller = scrollBodyRef.current
    if (!scroller) return
    const top = scroller.scrollTop + h.el.getBoundingClientRect().top - scroller.getBoundingClientRect().top - 28
    // Several headings may share the same scroll position at the end of a short document.
    const limit = scroller.scrollHeight - scroller.clientHeight
    endTarget.current = top >= limit && scroller.scrollTop < limit - 1 ? idx : null
    scroller.scrollTo({ top: idx === 0 && h.level === 1 ? 0 : top, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' })
    setActiveHeadingIdx(idx)
  }

  const diffComputed = useMemo(() => {
    if (!diffData) return null
    return computeLineDiff(diffData.original, diffData.modified)
  }, [diffData])

  const lang = useMemo(() => detectLanguage(path), [path])
  const lines = useMemo(
    () => (file ? file.content.replace(/\r\n/g, '\n').split('\n') : []),
    [file],
  )
  const highlightedLines = useMemo(() => {
    if (viewMode !== 'source' || lines.length > 4000) return null
    return lines.map((ln) => highlightCodeLine(ln, lang))
  }, [lines, lang, viewMode])

  const hlStart = line ?? 0
  const hlEnd = endLine && endLine >= hlStart ? endLine : hlStart
  const isDirectory = entries !== null || hasDirectorySuffix(path)
  const displayPath = /^\.[\\/]*$/.test(path) ? effectiveRoot : path
  const displayName = title || displayPath.split(/[\\/]/).filter(Boolean).at(-1) || displayPath || path
  const showToc = isMarkdown && file && viewMode === 'preview' && !loading && headings.length >= 2

  return (
    <aside
      ref={panelRef}
      className="aio-document flex h-full min-h-0 w-full flex-col overflow-hidden"
      style={{ backgroundColor: 'var(--bg-canvas)' }}
    >
      <div
        className="aio-document-bar flex h-[var(--panel-header-height)] shrink-0 items-center justify-between gap-2 border-b px-3 text-xs"
        style={{
          backgroundColor: 'var(--bg-chrome)',
          borderColor: 'var(--border-subtle)',
        }}
      >
        <div className="flex min-w-0 items-center gap-2">
          {trail.length > 1 && (
            <button type="button" className="aio-outline-trigger" aria-label="返回上一级" title="返回上一级"
              onClick={() => setVisits(trail.slice(0, -1))}>
              <ArrowLeft className="size-4" />
            </button>
          )}
          {isDirectory ? (
            <FolderOpen className="size-4 shrink-0 text-[var(--accent)]" />
          ) : showToc ? (
            wide ? (
              <button className="aio-outline-trigger" type="button" title={tocOpen ? '收起目录' : '展开目录'}
                aria-label={tocOpen ? '收起目录' : '展开目录'} aria-expanded={tocOpen} onClick={() => setTocOpen(!tocOpen)}>
                <ListTree className="size-4" />
              </button>
            ) : (
              <Popover className="shrink-0">
                <PopoverButton className="aio-outline-trigger" aria-label="文档目录" title="文档目录">
                  <ListTree className="size-4" />
                </PopoverButton>
                <PopoverPanel anchor={{ to: 'bottom start', gap: 6, padding: 10 }} className="aio-menu-surface aio-outline-popup">
                  {({ close }) => (
                    <DocumentOutline headings={headings} current={activeHeadingIdx}
                      onJump={(h, idx) => { jumpToHeading(h, idx); close() }} />
                  )}
                </PopoverPanel>
              </Popover>
            )
          ) : isImage ? (
            <ImageIcon className="h-4 w-4 shrink-0 text-[var(--text-secondary)]" />
          ) : isMarkdown ? (
            <FileText className="h-4 w-4 shrink-0" style={{ color: 'var(--accent)' }} />
          ) : (
            <FileCode2 className="h-4 w-4 shrink-0" style={{ color: 'var(--text-secondary)' }} />
          )}
          <button
            type="button"
            onClick={() => {
              void navigator.clipboard?.writeText(relPath || path)
              setCopiedPath(true)
              window.setTimeout(() => setCopiedPath(false), 1200)
            }}
            className="truncate text-[13px] font-medium transition-colors hover:underline"
            style={{ color: 'var(--text-primary)' }}
            title={`${relPath || path}\n点击复制路径`}
          >
            {displayName}
          </button>
          {copiedPath && (
            <span className="shrink-0 text-[11px] text-emerald-600">已复制</span>
          )}
          {line && !isDirectory && (
            <span
              className="shrink-0 rounded-full px-2 py-0.5 font-mono text-[10.5px]"
              style={{ backgroundColor: 'var(--accent-soft)', color: 'var(--accent)' }}
            >
              L{hlStart}
              {hlEnd > hlStart ? `-${hlEnd}` : ''}
            </span>
          )}
        </div>

        <div className="flex shrink-0 items-center gap-1.5">
          {entries && (
            <button className="aio-outline-trigger" type="button" title="刷新目录" aria-label="刷新目录"
              onClick={() => setRetry((v) => v + 1)}>
              <RefreshCw className="size-3.5" />
            </button>
          )}
          {file && (isMarkdown || diffComputed) && (
            <div
              className="aio-document-modes mr-0.5 flex h-7 items-center rounded-lg p-0.5 text-[11.5px]"
              style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))' }}
            >
              <button
                type="button"
                onClick={() => setViewMode(isMarkdown ? 'preview' : 'source')}
                className="h-full rounded-md px-2.5 font-medium transition-colors"
                style={{
                  backgroundColor:
                    (isMarkdown ? viewMode === 'preview' : viewMode === 'source')
                      ? 'var(--bg-elevated)'
                      : 'transparent',
                  color:
                    (isMarkdown ? viewMode === 'preview' : viewMode === 'source')
                      ? 'var(--text-primary)'
                      : 'var(--text-muted)',
                }}
              >
                {isMarkdown ? '预览' : '源码'}
              </button>
              {diffComputed ? (
                <button
                  type="button"
                  onClick={() => setViewMode('diff')}
                  className="inline-flex h-full items-center gap-1 rounded-md px-2.5 font-medium transition-colors"
                  style={{
                    backgroundColor: viewMode === 'diff' ? 'var(--bg-elevated)' : 'transparent',
                    color: viewMode === 'diff' ? 'var(--text-primary)' : 'var(--text-muted)',
                  }}
                >
                  <span>改动</span>
                  <span className="font-mono text-[10.5px] text-emerald-600">
                    +{diffComputed.added}
                  </span>
                  <span className="font-mono text-[10.5px] text-rose-500">
                    -{diffComputed.removed}
                  </span>
                </button>
              ) : (
                <button
                  type="button"
                  onClick={() => setViewMode('source')}
                  className="h-full rounded-md px-2.5 font-medium transition-colors"
                  style={{
                    backgroundColor: viewMode === 'source' ? 'var(--bg-elevated)' : 'transparent',
                    color: viewMode === 'source' ? 'var(--text-primary)' : 'var(--text-muted)',
                  }}
                >
                  源码
                </button>
              )}
            </div>
          )}

          {!isImage && file && !file.binary && (
            <button
              type="button"
              onClick={() => {
                void navigator.clipboard?.writeText(file.content)
                setCopiedContent(true)
                window.setTimeout(() => setCopiedContent(false), 1500)
              }}
              className="flex h-7 w-7 items-center justify-center rounded-lg transition-colors hover:bg-[var(--bg-hover)]"
              style={{ color: 'var(--text-secondary)' }}
              title={copiedContent ? '已复制全文' : '复制全文'}
            >
              {copiedContent ? (
                <Check className="h-3.5 w-3.5 text-emerald-500" />
              ) : (
                <Copy className="h-3.5 w-3.5" />
              )}
            </button>
          )}

          <button
            type="button"
            onClick={onClose}
            className="flex h-7 w-7 items-center justify-center rounded-lg transition-colors hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
            title="关闭文档面板 (Esc)"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </div>

      <div className="flex min-h-0 flex-1 overflow-hidden">
        {showToc && wide && tocOpen && (
          <DocumentOutline headings={headings} current={activeHeadingIdx} onJump={jumpToHeading} />
        )}

        {/* Document / Source / Diff Scroll Container */}
        <div
          ref={scrollBodyRef}
          onScroll={handleBodyScroll}
          className={`relative min-h-0 min-w-0 flex-1 overflow-y-auto ${
            isDirectory ? 'text-[13px]' : viewMode === 'preview'
              ? 'aio-document-body'
              : 'font-mono text-[13px] leading-[1.68]'
          }`}
          style={{ backgroundColor: 'var(--bg-canvas)' }}
        >
          {isImage ? (
            <ImagePreview key={path} src={client.fsImageURL(path, effectiveRoot)} alt={displayName} />
          ) : loading ? (
            <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: 'var(--text-muted)' }}>
              <Loader2 className="h-4 w-4 animate-spin" />
              <span>正在读取{isDirectory ? '目录' : '文件'}…</span>
            </div>
          ) : error ? (
            <div role="alert" className="mx-auto flex h-full max-w-sm flex-col items-center justify-center gap-2 px-4 text-center font-sans">
              <FileQuestion className="mb-1 h-7 w-7 text-[var(--text-muted)]" strokeWidth={1.5} />
              <p className="text-[13px] font-medium text-[var(--text-primary)]">{error}</p>
              <code className="max-w-full break-all text-[11.5px] text-[var(--text-muted)]">{path}</code>
              <button type="button" onClick={() => setRetry((v) => v + 1)}
                className="mt-2 inline-flex items-center gap-1.5 rounded-lg bg-[var(--bg-hover)] px-3 py-1.5 text-xs text-[var(--text-secondary)] hover:text-[var(--accent)]">
                <RefreshCw className="h-3.5 w-3.5" />重新加载
              </button>
            </div>
          ) : entries ? (
            <DirectoryListing entries={entries} onOpen={(entry) => openPath({
              path: entry.path + (entry.is_dir ? '/' : ''),
              rootDir: effectiveRoot,
            }, entry.path)} />
          ) : file?.binary ? (
            <div className="p-4 text-xs" style={{ color: 'var(--text-muted)' }}>
              该文件为二进制文件，暂不支持文本预览。
            </div>
          ) : viewMode === 'preview' && file ? (
            <div ref={mdContainerRef} className="aio-document-copy mx-auto max-w-[740px] select-text">
              <FormattedMarkdown
                text={file.content}
                rootDir={effectiveRoot}
                onOpenPath={openPath}
                documentPath={inlineContent !== undefined && rootDir ? undefined : absolute ? relPath || path : file.path}
              />
            </div>
          ) : viewMode === 'diff' && diffComputed ? (
            <div className="select-text py-3">
              {diffComputed.lines.map((dl, idx) => {
                const bg =
                  dl.kind === 'add'
                    ? 'rgba(16, 185, 129, 0.11)'
                    : dl.kind === 'del'
                      ? 'rgba(244, 63, 94, 0.11)'
                      : 'transparent'
                const sign = dl.kind === 'add' ? '+' : dl.kind === 'del' ? '-' : ' '
                const signColor =
                  dl.kind === 'add'
                    ? '#16a34a'
                    : dl.kind === 'del'
                      ? '#e11d48'
                      : 'var(--text-muted)'
                return (
                  <div key={idx} className="flex px-3" style={{ backgroundColor: bg }}>
                    <span
                      className="w-9 shrink-0 select-none pr-2 text-right text-[11.5px] tabular-nums opacity-55"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      {dl.oldNo ?? ''}
                    </span>
                    <span
                      className="w-9 shrink-0 select-none pr-2.5 text-right text-[11.5px] tabular-nums opacity-55"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      {dl.newNo ?? ''}
                    </span>
                    <span className="w-4 shrink-0 select-none font-semibold" style={{ color: signColor }}>
                      {sign}
                    </span>
                    <span className="min-w-0 flex-1 whitespace-pre-wrap break-all" style={{ color: 'var(--text-primary)' }}>
                      {dl.text || ' '}
                    </span>
                  </div>
                )
              })}
            </div>
          ) : (
            <div className="select-text py-3">
              {lines.map((ln, idx) => {
                const lineNo = idx + 1
                const isTarget = hlStart > 0 && lineNo >= hlStart && lineNo <= hlEnd
                const html = highlightedLines?.[idx]
                return (
                  <div
                    key={lineNo}
                    ref={lineNo === hlStart ? targetLineRef : undefined}
                    className="flex px-4"
                    style={{
                      backgroundColor: isTarget ? 'var(--accent-soft)' : 'transparent',
                    }}
                  >
                    <span
                      className="mr-4 w-10 shrink-0 select-none text-right tabular-nums"
                      style={{
                        color: isTarget ? 'var(--accent)' : 'var(--text-muted)',
                        fontWeight: isTarget ? 600 : 400,
                      }}
                    >
                      {lineNo}
                    </span>
                    {html ? (
                      <span
                        className="hljs min-w-0 flex-1 whitespace-pre-wrap break-all !bg-transparent !p-0"
                        dangerouslySetInnerHTML={{ __html: html }}
                      />
                    ) : (
                      <span
                        className="min-w-0 flex-1 whitespace-pre-wrap break-all"
                        style={{ color: 'var(--text-primary)' }}
                      >
                        {ln || ' '}
                      </span>
                    )}
                  </div>
                )
              })}
            </div>
          )}
        </div>
      </div>
    </aside>
  )
}
