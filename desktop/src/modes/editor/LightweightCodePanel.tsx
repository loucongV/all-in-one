import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useStore } from 'zustand'
import { createEditorView } from './editorView'
import hljs from '../../utils/hljs'
import {
  Check,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  FileCode2,
  FileDiff,
  Folder,
  FolderOpen,
  Loader2,
  MessageSquarePlus,
  PanelLeftOpen,
  Search,
  Send,
  ShieldCheck,
  Trash2,
  X,
} from 'lucide-react'
import { FormattedMarkdown } from '../../components/FormattedMarkdown'
import { ImagePreview, isImagePath } from '../../components/ImagePreview'
import { useAppStore } from '../../stores/appStore'
import type {
  FSFileContent,
  FSTreeEntry,
  GitFileDiffContent,
  GitFileStatus,
  WorkspaceContext,
} from '../../types'
import { runLabel } from '../../utils/format'

interface LightweightCodePanelProps {
  context: WorkspaceContext
  isSolo: boolean
  onToggleSolo: () => void
  onClosePanel: () => void
}

interface DiffLine {
  kind: 'ctx' | 'add' | 'del'
  oldNo?: number
  newNo?: number
  text: string
}

const IDE_NOISE_PATTERNS = [
  /(^|\/)\.(classpath|factorypath|project|DS_Store)$/i,
  /(^|\/)\.(settings|idea|vscode|gradle)\//i,
  /\.iml$/i,
]

function isIdeNoiseFile(path: string): boolean {
  return IDE_NOISE_PATTERNS.some((re) => re.test(path))
}

function isMarkdownPath(path?: string | null): boolean {
  return Boolean(path && /\.(md|markdown|mdx)$/i.test(path))
}

function detectHljsLang(path?: string | null): string | undefined {
  if (!path) return undefined
  const ext = path.split('.').pop()?.toLowerCase() ?? ''
  const map: Record<string, string> = {
    ts: 'typescript',
    tsx: 'typescript',
    js: 'javascript',
    jsx: 'javascript',
    go: 'go',
    java: 'java',
    py: 'python',
    rs: 'rust',
    sql: 'sql',
    json: 'json',
    yml: 'yaml',
    yaml: 'yaml',
    sh: 'bash',
    bash: 'bash',
    css: 'css',
    html: 'xml',
    xml: 'xml',
    md: 'markdown',
    dockerfile: 'dockerfile',
  }
  return map[ext]
}

function highlightCodeLine(text: string, lang?: string): string | null {
  if (!text || !lang || text.length > 600) return null
  try {
    if (!hljs.getLanguage(lang)) return null
    return hljs.highlight(text, { language: lang, ignoreIllegals: true }).value
  } catch {
    return null
  }
}

function computeUnifiedDiff(original: string, modified: string): DiffLine[] {
  const a = original === '' ? [] : original.replace(/\r\n/g, '\n').split('\n')
  const b = modified === '' ? [] : modified.replace(/\r\n/g, '\n').split('\n')

  if (a.length * b.length > 1_200_000) {
    const out: DiffLine[] = []
    let prefix = 0
    while (prefix < a.length && prefix < b.length && a[prefix] === b[prefix]) {
      out.push({ kind: 'ctx', oldNo: prefix + 1, newNo: prefix + 1, text: a[prefix] })
      prefix++
    }
    let suffix = 0
    while (
      suffix < a.length - prefix &&
      suffix < b.length - prefix &&
      a[a.length - 1 - suffix] === b[b.length - 1 - suffix]
    ) {
      suffix++
    }
    for (let i = prefix; i < a.length - suffix; i++) {
      out.push({ kind: 'del', oldNo: i + 1, text: a[i] })
    }
    for (let j = prefix; j < b.length - suffix; j++) {
      out.push({ kind: 'add', newNo: j + 1, text: b[j] })
    }
    for (let k = 0; k < suffix; k++) {
      const ai = a.length - suffix + k
      const bi = b.length - suffix + k
      out.push({ kind: 'ctx', oldNo: ai + 1, newNo: bi + 1, text: a[ai] })
    }
    return out
  }

  const n = a.length
  const m = b.length
  const dp: Uint32Array[] = Array.from({ length: n + 1 }, () => new Uint32Array(m + 1))
  for (let i = n - 1; i >= 0; i--) {
    const row = dp[i]
    const nextRow = dp[i + 1]
    for (let j = m - 1; j >= 0; j--) {
      if (a[i] === b[j]) {
        row[j] = nextRow[j + 1] + 1
      } else {
        row[j] = nextRow[j] >= row[j + 1] ? nextRow[j] : row[j + 1]
      }
    }
  }

  const out: DiffLine[] = []
  let i = 0
  let j = 0
  while (i < n && j < m) {
    if (a[i] === b[j]) {
      out.push({ kind: 'ctx', oldNo: i + 1, newNo: j + 1, text: a[i] })
      i++
      j++
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      out.push({ kind: 'del', oldNo: i + 1, text: a[i] })
      i++
    } else {
      out.push({ kind: 'add', newNo: j + 1, text: b[j] })
      j++
    }
  }
  while (i < n) {
    out.push({ kind: 'del', oldNo: i + 1, text: a[i] })
    i++
  }
  while (j < m) {
    out.push({ kind: 'add', newNo: j + 1, text: b[j] })
    j++
  }
  return out
}

function statusBadge(label: string): { color: string; bg: string } {
  const s = (label || '').toUpperCase()
  if (s === 'M') return { color: '#d97706', bg: 'rgba(217, 119, 6, 0.12)' }
  if (s === 'A' || s === 'U' || s === '?') return { color: '#16a34a', bg: 'rgba(22, 163, 74, 0.12)' }
  if (s === 'D') return { color: '#e11d48', bg: 'rgba(225, 29, 72, 0.12)' }
  return { color: 'var(--accent)', bg: 'var(--accent-soft)' }
}

function statusPriority(label: string): number {
  const s = (label || '').toUpperCase()
  if (s === 'M') return 0
  if (s === 'A' || s === 'R') return 1
  if (s === 'D') return 2
  return 3 // untracked U / ?
}

export function LightweightCodePanel({
  context,
  onClosePanel,
}: LightweightCodePanelProps) {
  const client = useAppStore((s) => s.client)
  const setGitChangeCount = useAppStore((s) => s.setGitChangeCount)
  const allRuns = useAppStore((s) => s.runs)
  const rootDir = context.rootDir
  const taskId = context.taskId ?? ''
  const taskRuns = useMemo(
    () => (taskId ? allRuns.filter((r) => r.task_id === taskId) : []),
    [allRuns, taskId],
  )

  // WorkspaceCanvas keys this component by session and root, including same-project sessions.
  const [view] = useState(() => {
    const saved = useAppStore.getState().contextLayouts[context.id]?.editorView
    return saved?.rootDir === rootDir ? saved : createEditorView(rootDir)
  })
  useLayoutEffect(() => {
    useAppStore.getState().rememberEditor(context.id, view)
  }, [context.id, view])
  const {
    tab, railWidth, railCollapsed, fileQuery, selectedFilePath, mdPreview,
    showNoiseFiles, selectedDiffPath, diffViewMode, onlyChangedHunks,
    comments, draftLine, draftComment, reviewRunId, submittingReview, reviewNotice,
  } = useStore(view.store)
  const updateView = view.store.setState
  const [railResizing, setRailResizing] = useState(false)

  const startRailResize = (e: React.MouseEvent<HTMLDivElement>) => {
    e.preventDefault()
    const startX = e.clientX
    const startW = railWidth
    setRailResizing(true)
    const prevCursor = document.body.style.cursor
    const prevSelect = document.body.style.userSelect
    document.body.style.cursor = 'col-resize'
    document.body.style.userSelect = 'none'
    document.body.classList.add('aio-resizing')

    let latestW = startW
    let snappedClosed = false
    const onMove = (ev: MouseEvent) => {
      const raw = startW + (ev.clientX - startX)
      if (raw < 110) {
        snappedClosed = true
        return
      }
      snappedClosed = false
      latestW = Math.max(160, Math.min(420, Math.round(raw)))
      updateView({ railWidth: latestW })
    }
    const onUp = () => {
      window.removeEventListener('mousemove', onMove)
      window.removeEventListener('mouseup', onUp)
      document.body.style.cursor = prevCursor
      document.body.style.userSelect = prevSelect
      document.body.classList.remove('aio-resizing')
      setRailResizing(false)
      if (snappedClosed) {
        updateView({ railCollapsed: true })
        return
      }
      try {
        localStorage.setItem('aio_code_rail_width_v1', String(latestW))
      } catch {
        // ignore
      }
    }
    window.addEventListener('mousemove', onMove)
    window.addEventListener('mouseup', onUp)
  }

  // Diff state + Inline Review Comments (Vibe Kanban inspired)
  const [changedFiles, setChangedFiles] = useState<GitFileStatus[] | null>(null)
  const [diffContent, setDiffContent] = useState<GitFileDiffContent | null>(null)
  const [loadingDiff, setLoadingDiff] = useState(false)
  useEffect(() => {
    if (taskRuns.length && !taskRuns.some((r) => r.id === reviewRunId)) {
      const qa = taskRuns.find((r) => r.role === 'qa')
      updateView({ reviewRunId: qa?.id ?? taskRuns[taskRuns.length - 1].id })
    }
  }, [taskRuns, reviewRunId, updateView])

  const addInlineComment = () => {
    if (!draftLine || !draftComment.trim()) return
    updateView({
      comments: [...comments, {
        ...draftLine,
        id: `c-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`,
        comment: draftComment.trim(),
      }],
      draftLine: null,
      draftComment: '',
    })
  }

  const sendReviewOrFix = async (mode: 'review' | 'fix') => {
    if (!client || !taskId || submittingReview) return
    updateView({ submittingReview: true, reviewNotice: '' })
    try {
      await client.triggerCrossReview(taskId, {
        reviewer_run_id: reviewRunId || undefined,
        mode,
        comments: comments.map(({ path, line, snippet, comment }) => ({ path, line, snippet, comment })),
      })
      const reviewNotice = mode === 'fix' ? '已将行内批注发给成员修复' : '已发起基于真实 Diff 的交叉评审'
      updateView((state) => ({
        reviewNotice,
        comments: mode === 'fix' ? state.comments.filter((c) => !comments.includes(c)) : state.comments,
      }))
      window.setTimeout(() => {
        if (view.store.getState().reviewNotice === reviewNotice) updateView({ reviewNotice: '' })
      }, 3200)
    } catch (ex) {
      updateView({ reviewNotice: ex instanceof Error ? ex.message : String(ex) })
    } finally {
      updateView({ submittingReview: false })
    }
  }

  // File tree state
  const [treeEntries, setTreeEntries] = useState<FSTreeEntry[]>([])
  const [expandedDirs, setExpandedDirs] = useState<Record<string, FSTreeEntry[]>>({})
  const [allFiles, setAllFiles] = useState<string[]>([])
  const [highlightLine, setHighlightLine] = useState<number | null>(null)
  const [fileContent, setFileContent] = useState<FSFileContent | null>(null)
  const [loadingFile, setLoadingFile] = useState(false)
  const [copiedPath, setCopiedPath] = useState(false)

  const targetLineRef = useRef<HTMLDivElement | null>(null)

  const { visibleChanges, hiddenNoiseCount } = useMemo(() => {
    const sorted = [...(changedFiles ?? [])].sort((a, b) => {
      const pa = statusPriority(a.status_label)
      const pb = statusPriority(b.status_label)
      if (pa !== pb) return pa - pb
      return a.path.localeCompare(b.path)
    })
    if (showNoiseFiles) {
      return { visibleChanges: sorted, hiddenNoiseCount: 0 }
    }
    const clean: GitFileStatus[] = []
    let hidden = 0
    for (const f of sorted) {
      if (isIdeNoiseFile(f.path)) {
        hidden++
      } else {
        clean.push(f)
      }
    }
    return { visibleChanges: clean, hiddenNoiseCount: hidden }
  }, [changedFiles, showNoiseFiles])

  // Group visible changes by top-level sub-repo when multi-repo paths are present
  const groupedChanges = useMemo(() => {
    const groups = new Map<string, GitFileStatus[]>()
    const topSegments = new Set(
      visibleChanges.map((f) => (f.path.includes('/') ? f.path.split('/')[0] : '')),
    )
    const useGroups = topSegments.size > 1 && !topSegments.has('')

    if (!useGroups) {
      return [{ group: '', files: visibleChanges }]
    }
    for (const f of visibleChanges) {
      const g = f.path.split('/')[0]
      const list = groups.get(g) ?? []
      list.push(f)
      groups.set(g, list)
    }
    return Array.from(groups.entries()).map(([group, files]) => ({ group, files }))
  }, [visibleChanges])

  const refreshGit = useCallback(async () => {
    if (!client || !rootDir) return
    try {
      const st = await client.gitStatus(rootDir)
      const list: GitFileStatus[] = []
      if (st.is_multi_repo && st.repos) {
        for (const repo of st.repos) {
          for (const f of repo.files ?? []) {
            list.push(f)
          }
        }
      } else {
        list.push(...(st.files ?? []))
      }
      setChangedFiles(list)
      const cleanCount = list.filter((f) => !isIdeNoiseFile(f.path)).length
      setGitChangeCount(rootDir, cleanCount)
    } catch {
      setChangedFiles([])
    }
  }, [client, rootDir, setGitChangeCount])

  // Wait for the first status response before validating a restored selection.
  useEffect(() => {
    if (!changedFiles || visibleChanges.some((f) => f.path === selectedDiffPath)) return
    const path = visibleChanges[0]?.path ?? null
    if (path !== selectedDiffPath) updateView({ selectedDiffPath: path, diffViewMode: 'diff' })
  }, [changedFiles, visibleChanges, selectedDiffPath, updateView])

  const [treeReady, setTreeReady] = useState(false)
  useEffect(() => {
    if (!client || !rootDir) return
    let cancelled = false
    void refreshGit()
    const readDirectory = (path: string) => client.listFSTree(rootDir, path, 1).catch(() => [])
    const expanded = Array.from(view.expandedPaths, async (path) => [path, await readDirectory(path)] as const)
    void Promise.all([readDirectory(''), Promise.all(expanded)])
      .then(([entries, children]) => {
        if (cancelled) return
        setTreeEntries(entries)
        setExpandedDirs(Object.fromEntries(children))
        setTreeReady(true)
      })
    return () => { cancelled = true }
  }, [client, rootDir, refreshGit, view])

  useEffect(() => {
    if (!rootDir) return
    const timer = window.setInterval(() => void refreshGit(), 10000)
    return () => window.clearInterval(timer)
  }, [rootDir, refreshGit])

  useEffect(() => {
    if (!client || !rootDir || tab !== 'diff' || !selectedDiffPath) {
      setDiffContent(null)
      return
    }
    let cancelled = false
    setLoadingDiff(true)
    void client
      .gitFileDiff(rootDir, selectedDiffPath, false)
      .then((res) => {
        if (!cancelled) setDiffContent(res)
      })
      .catch(() => {
        if (!cancelled) setDiffContent(null)
      })
      .finally(() => {
        if (!cancelled) setLoadingDiff(false)
      })
    return () => {
      cancelled = true
    }
  }, [client, rootDir, tab, selectedDiffPath])

  useEffect(() => {
    if (!client || !rootDir || tab !== 'files' || !selectedFilePath || isImagePath(selectedFilePath)) {
      setFileContent(null)
      setLoadingFile(false)
      return
    }
    let cancelled = false
    setLoadingFile(true)
    void client
      .readFSFile(rootDir, selectedFilePath)
      .then((res) => {
        if (!cancelled) setFileContent(res)
      })
      .catch(() => {
        if (!cancelled) setFileContent(null)
      })
      .finally(() => {
        if (!cancelled) setLoadingFile(false)
      })
    return () => {
      cancelled = true
    }
  }, [client, rootDir, tab, selectedFilePath])

  useEffect(() => {
    if (highlightLine && targetLineRef.current) {
      targetLineRef.current.scrollIntoView({ block: 'center' })
    }
  }, [highlightLine, fileContent])

  useEffect(() => {
    if (tab !== 'files' || !client || !rootDir || allFiles.length > 0) return
    void client
      .listAllFiles(rootDir)
      .then((list) => setAllFiles(list))
      .catch(() => {})
  }, [tab, client, rootDir, allFiles.length])

  const filteredSearchFiles = useMemo(() => {
    const q = fileQuery.trim().toLowerCase()
    if (!q) return []
    return allFiles.filter((p) => p.toLowerCase().includes(q)).slice(0, 80)
  }, [allFiles, fileQuery])

  const diffLines = useMemo(() => {
    if (!diffContent) return []
    const all = computeUnifiedDiff(diffContent.original, diffContent.modified)
    if (!onlyChangedHunks) return all
    const keep = new Array<boolean>(all.length).fill(false)
    const contextRadius = 3
    for (let i = 0; i < all.length; i++) {
      if (all[i].kind !== 'ctx') {
        for (let k = Math.max(0, i - contextRadius); k <= Math.min(all.length - 1, i + contextRadius); k++) {
          keep[k] = true
        }
      }
    }
    const compact: (DiffLine | { kind: 'sep'; skipped: number })[] = []
    let skipped = 0
    for (let i = 0; i < all.length; i++) {
      if (keep[i]) {
        if (skipped > 0) {
          compact.push({ kind: 'sep', skipped })
          skipped = 0
        }
        compact.push(all[i])
      } else {
        skipped++
      }
    }
    if (skipped > 0 && compact.length > 0) {
      compact.push({ kind: 'sep', skipped })
    }
    return compact
  }, [diffContent, onlyChangedHunks])

  const diffStats = useMemo(() => {
    let added = 0
    let deleted = 0
    for (const ln of diffLines) {
      if (ln.kind === 'add') added++
      else if (ln.kind === 'del') deleted++
    }
    return { added, deleted }
  }, [diffLines])

  const toggleDir = async (entry: FSTreeEntry) => {
    if (!client || !rootDir) return
    if (expandedDirs[entry.path]) {
      const next = { ...expandedDirs }
      for (const path of view.expandedPaths) {
        if (path !== entry.path && !path.startsWith(entry.path + '/')) continue
        view.expandedPaths.delete(path)
        delete next[path]
      }
      setExpandedDirs(next)
      return
    }
    view.expandedPaths.add(entry.path)
    try {
      const children = entry.children?.length ? entry.children : await client.listFSTree(rootDir, entry.path, 1)
      if (!view.expandedPaths.has(entry.path)) return
      setExpandedDirs((prev) => ({ ...prev, [entry.path]: children }))
    } catch {
      view.expandedPaths.delete(entry.path)
    }
  }

  const renderTree = (entries: FSTreeEntry[], depth = 0) =>
    entries.map((entry) => {
      if (entry.is_dir) {
        const children = expandedDirs[entry.path]
        const isOpen = Boolean(children)
        return (
          <div key={entry.path}>
            <button
              type="button"
              onClick={() => void toggleDir(entry)}
              className="flex w-full items-center gap-1.5 rounded-md py-1 pr-2 text-left text-xs transition-colors hover:bg-[var(--bg-hover)]"
              style={{ paddingLeft: `${depth * 12 + 8}px`, color: 'var(--text-secondary)' }}
            >
              {isOpen ? (
                <ChevronDown className="h-3 w-3 shrink-0 opacity-60" />
              ) : (
                <ChevronRight className="h-3 w-3 shrink-0 opacity-60" />
              )}
              {isOpen ? (
                <FolderOpen className="h-3.5 w-3.5 shrink-0 opacity-75" />
              ) : (
                <Folder className="h-3.5 w-3.5 shrink-0 opacity-75" />
              )}
              <span className="truncate">{entry.name}</span>
            </button>
            {isOpen && children && renderTree(children, depth + 1)}
          </div>
        )
      }
      const active = selectedFilePath === entry.path
      return (
        <button
          key={entry.path}
          type="button"
          onClick={() => {
            updateView({ selectedFilePath: entry.path })
            setHighlightLine(null)
          }}
          className="flex w-full items-center gap-1.5 rounded-md py-1 pr-2 text-left text-xs transition-colors hover:bg-[var(--bg-hover)]"
          style={{
            paddingLeft: `${depth * 12 + 22}px`,
            backgroundColor: active ? 'var(--bg-active)' : 'transparent',
            color: active ? 'var(--text-primary)' : 'var(--text-secondary)',
          }}
        >
          <FileCode2 className="h-3.5 w-3.5 shrink-0 opacity-65" />
          <span className="truncate">{entry.name}</span>
        </button>
      )
    })

  const activePath = tab === 'diff' ? selectedDiffPath : selectedFilePath
  const bodyRef = useRef<HTMLDivElement>(null)
  const railRef = useRef<HTMLDivElement>(null)
  const restoreBody = useRef(view.scrollTop > 0)
  const restoreRail = useRef(view.railTop > 0)
  useLayoutEffect(() => {
    if (restoreBody.current && bodyRef.current && (tab === 'diff' ? diffContent : fileContent)) {
      bodyRef.current.scrollTop = view.scrollTop
      restoreBody.current = false
    }
    const ready = tab === 'diff' ? changedFiles !== null : fileQuery ? allFiles.length > 0 : treeReady
    if (restoreRail.current && ready && railRef.current) {
      railRef.current.scrollTop = view.railTop
      restoreRail.current = false
    }
  }, [tab, diffContent, fileContent, changedFiles, fileQuery, allFiles, treeReady, railCollapsed, view])

  useLayoutEffect(() => () => {
    if (!restoreBody.current && bodyRef.current) view.scrollTop = bodyRef.current.scrollTop
    if (!restoreRail.current && railRef.current) view.railTop = railRef.current.scrollTop
  }, [view])

  const activeLang = useMemo(() => detectHljsLang(activePath), [activePath])
  const activeIsMd = isMarkdownPath(activePath)
  const lineWrapCls = 'whitespace-pre-wrap break-all'

  return (
    <div className="flex h-full flex-col overflow-hidden" style={{ backgroundColor: 'var(--bg-canvas)' }}>
      {/* Single Unified Header Row (Zero Stacked Toolbars) */}
      <div
        className="flex h-[var(--panel-header-height)] shrink-0 items-center justify-between gap-3 border-b pr-3 text-xs"
        style={{ backgroundColor: 'var(--bg-chrome)', borderColor: 'var(--border-subtle)' }}
      >
        {/* Left area aligned over the resizable file rail: Diff / Files switch */}
        <div
          className={`flex h-full shrink-0 items-center gap-1.5 px-2.5 ${railCollapsed ? '' : 'border-r'}`}
          style={
            railCollapsed
              ? undefined
              : {
                  width: railWidth + 1,
                  borderColor: 'var(--border-subtle)',
                  backgroundColor: 'var(--bg-shell)',
                }
          }
        >
          {railCollapsed && (
            <button
              type="button"
              onClick={() => updateView({ railCollapsed: false })}
              className="flex h-7 w-7 shrink-0 items-center justify-center rounded-md transition-colors hover:bg-[var(--bg-hover)] hover:text-[var(--text-primary)]"
              style={{ color: 'var(--text-secondary)' }}
              aria-label="展开文件侧栏"
              title="展开文件侧栏"
            >
              <PanelLeftOpen className="h-3.5 w-3.5" />
            </button>
          )}
          <div
            className={`flex h-7 items-center rounded-lg p-0.5 text-[11.5px] ${railCollapsed ? 'w-28' : 'w-full'}`}
            style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))' }}
          >
            <button
              type="button"
              onClick={() => updateView({ tab: 'diff' })}
              className="flex h-full flex-1 items-center justify-center gap-1 rounded-md font-medium transition-colors"
              style={{
                backgroundColor: tab === 'diff' ? 'var(--bg-elevated)' : 'transparent',
                color: tab === 'diff' ? 'var(--text-primary)' : 'var(--text-muted)',
              }}
            >
              <span>改动</span>
              {visibleChanges.length > 0 && (
                <span className="font-mono text-[10.5px] tabular-nums opacity-70">
                  {visibleChanges.length}
                </span>
              )}
            </button>
            <button
              type="button"
              onClick={() => updateView({ tab: 'files' })}
              className="flex h-full flex-1 items-center justify-center rounded-md font-medium transition-colors"
              style={{
                backgroundColor: tab === 'files' ? 'var(--bg-elevated)' : 'transparent',
                color: tab === 'files' ? 'var(--text-primary)' : 'var(--text-muted)',
              }}
            >
              <span>文件</span>
            </button>
          </div>
        </div>

        {/* Center: Active filename (click to copy path) + diff +/- count */}
        <div className="flex min-w-0 flex-1 items-center gap-2">
          {activePath && (
            <button
              type="button"
              onClick={() => {
                void navigator.clipboard?.writeText(activePath)
                setCopiedPath(true)
                window.setTimeout(() => setCopiedPath(false), 1400)
              }}
              className="flex min-w-0 items-center gap-1.5 rounded-md px-1.5 py-0.5 text-left transition-colors hover:bg-[var(--bg-hover)]"
              title={`点击复制路径：${activePath}`}
            >
              <span className="truncate font-mono text-[12px] font-medium" style={{ color: 'var(--text-primary)' }}>
                {activePath.split('/').pop()}
              </span>
              {copiedPath ? (
                <span className="inline-flex shrink-0 items-center gap-0.5 text-[11px] text-emerald-600 dark:text-emerald-400">
                  <Check className="h-3 w-3" />
                  已复制
                </span>
              ) : (
                <span className="hidden truncate font-mono text-[10.5px] xl:inline" style={{ color: 'var(--text-muted)' }}>
                  {activePath}
                </span>
              )}
            </button>
          )}
          {tab === 'diff' && activePath && (diffStats.added > 0 || diffStats.deleted > 0) && (
            <span className="flex shrink-0 items-center gap-1 font-mono text-[11px] tabular-nums">
              <span className="text-emerald-600 dark:text-emerald-400">+{diffStats.added}</span>
              <span className="text-rose-500">-{diffStats.deleted}</span>
            </span>
          )}
        </div>

        {/* Right: Cross-Review + View Toggle + Close */}
        <div className="flex shrink-0 items-center gap-1.5">
          {tab === 'diff' && taskId && taskRuns.length > 0 && visibleChanges.length > 0 && (
            <button
              type="button"
              disabled={submittingReview}
              onClick={() => void sendReviewOrFix('review')}
              title="基于当前真实 Diff 一键拉起团队交叉评审（只读审查，结果返回群聊）"
              className="inline-flex h-7 items-center gap-1 rounded-lg border px-2 text-[11px] font-medium transition-colors hover:bg-[var(--bg-hover)] disabled:opacity-50"
              style={{ borderColor: 'var(--border-subtle)', color: 'var(--accent)' }}
            >
              <ShieldCheck className="h-3.5 w-3.5" />
              <span>{submittingReview ? '派发中…' : '交叉评审'}</span>
            </button>
          )}
          {tab === 'diff' && diffContent && (
            <div
              className="flex h-7 items-center rounded-lg p-0.5 text-[11px]"
              style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))' }}
            >
              <button
                type="button"
                onClick={() => updateView({ diffViewMode: 'diff' })}
                className="h-full rounded-md px-2.5 font-medium transition-colors"
                style={{
                  backgroundColor: diffViewMode === 'diff' ? 'var(--bg-elevated)' : 'transparent',
                  color: diffViewMode === 'diff' ? 'var(--text-primary)' : 'var(--text-muted)',
                }}
              >
                改动
              </button>
              <button
                type="button"
                onClick={() => updateView({ diffViewMode: activeIsMd ? 'preview' : 'source' })}
                className="h-full rounded-md px-2.5 font-medium transition-colors"
                style={{
                  backgroundColor: diffViewMode !== 'diff' ? 'var(--bg-elevated)' : 'transparent',
                  color: diffViewMode !== 'diff' ? 'var(--text-primary)' : 'var(--text-muted)',
                }}
              >
                {activeIsMd ? '预览' : '全文'}
              </button>
            </div>
          )}

          {tab === 'files' && activeIsMd && (
            <div
              className="flex h-7 items-center rounded-lg p-0.5 text-[11px]"
              style={{ backgroundColor: 'var(--bg-surface, var(--bg-panel))' }}
            >
              <button
                type="button"
                onClick={() => updateView({ mdPreview: true })}
                className="h-full rounded-md px-2 font-medium transition-colors"
                style={{
                  backgroundColor: mdPreview ? 'var(--bg-elevated)' : 'transparent',
                  color: mdPreview ? 'var(--text-primary)' : 'var(--text-muted)',
                }}
              >
                预览
              </button>
              <button
                type="button"
                onClick={() => updateView({ mdPreview: false })}
                className="h-full rounded-md px-2 font-medium transition-colors"
                style={{
                  backgroundColor: !mdPreview ? 'var(--bg-elevated)' : 'transparent',
                  color: !mdPreview ? 'var(--text-primary)' : 'var(--text-muted)',
                }}
              >
                源码
              </button>
            </div>
          )}

          <button
            type="button"
            onClick={onClosePanel}
            className="flex h-7 w-7 items-center justify-center rounded-md transition-colors hover:bg-[var(--bg-hover)]"
            style={{ color: 'var(--text-secondary)' }}
            title="返回对话"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      </div>

      {/* Main Split: Resizable File Rail + Full-Width Code/Diff/Preview Canvas */}
      <div className="flex min-h-0 flex-1 overflow-hidden">
        {!railCollapsed && (
          <>
            <div
              className="flex shrink-0 flex-col"
              style={{ width: railWidth, backgroundColor: 'var(--bg-shell)' }}
            >
            {tab === 'diff' ? (
              <>
                <div ref={railRef} className="min-h-0 flex-1 overflow-y-auto p-1.5">
                  {visibleChanges.length === 0 ? (
                    <div className="px-3 py-10 text-center text-xs" style={{ color: 'var(--text-muted)' }}>
                      工作区暂无业务代码改动
                    </div>
                  ) : (
                    <div className="space-y-2.5">
                      {groupedChanges.map(({ group, files }) => (
                        <div key={group || 'root'} className="space-y-0.5">
                          {group && (
                            <div
                              className="truncate px-2 pt-1 text-[10.5px] font-semibold uppercase tracking-wide"
                              style={{ color: 'var(--text-muted)' }}
                              title={group}
                            >
                              {group}
                            </div>
                          )}
                          {files.map((f) => {
                            const active = selectedDiffPath === f.path
                            const base = f.path.split('/').pop() || f.path
                            const relInsideGroup = group ? f.path.slice(group.length + 1) : f.path
                            const subDir = relInsideGroup.includes('/')
                              ? relInsideGroup.slice(0, relInsideGroup.lastIndexOf('/'))
                              : ''
                            const badge = statusBadge(f.status_label)
                            return (
                              <button
                                key={f.path}
                                type="button"
                                onClick={() => updateView({ selectedDiffPath: f.path, diffViewMode: 'diff' })}
                                className="flex w-full items-center justify-between gap-1.5 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-[var(--bg-hover)]"
                                style={{
                                  backgroundColor: active ? 'var(--sidebar-active-bg, var(--bg-active))' : 'transparent',
                                  color: active ? 'var(--text-primary)' : 'var(--text-secondary)',
                                }}
                                title={f.path}
                              >
                                <div className="min-w-0 flex-1">
                                  <div className={`truncate text-[12px] ${active ? 'font-semibold' : 'font-medium'}`}>
                                    {base}
                                  </div>
                                  {subDir && (
                                    <div className="truncate font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
                                      {subDir}
                                    </div>
                                  )}
                                </div>
                                <span
                                  className="shrink-0 rounded px-1 py-0.5 font-mono text-[9.5px] font-semibold leading-none"
                                  style={{ color: badge.color, backgroundColor: badge.bg }}
                                >
                                  {f.status_label}
                                </span>
                              </button>
                            )
                          })}
                        </div>
                      ))}
                    </div>
                  )}
                </div>

                {/* Subtle IDE noise filter toggle at bottom of rail */}
                {(hiddenNoiseCount > 0 || showNoiseFiles) && (
                  <div className="shrink-0 border-t px-2 py-1.5" style={{ borderColor: 'var(--border-subtle)' }}>
                    <button
                      type="button"
                      onClick={() => updateView({ showNoiseFiles: !showNoiseFiles })}
                      className="w-full truncate rounded px-1.5 py-0.5 text-left text-[10.5px] transition-colors hover:bg-[var(--bg-hover)]"
                      style={{ color: 'var(--text-muted)' }}
                    >
                      {showNoiseFiles
                        ? '隐藏 IDE 配置文件'
                        : `已过滤 ${hiddenNoiseCount} 个 IDE 配置文件`}
                    </button>
                  </div>
                )}
              </>
            ) : (
              <>
                <div
                  className="flex shrink-0 items-center gap-1.5 border-b px-2.5 py-1.5"
                  style={{ borderColor: 'var(--border-subtle)' }}
                >
                  <Search className="h-3.5 w-3.5 shrink-0" style={{ color: 'var(--text-muted)' }} />
                  <input
                    value={fileQuery}
                    onChange={(e) => updateView({ fileQuery: e.target.value })}
                    placeholder="快速找文件…"
                    className="min-w-0 flex-1 bg-transparent text-xs outline-none"
                    style={{ color: 'var(--text-primary)' }}
                  />
                  {fileQuery && (
                    <button
                      type="button"
                      onClick={() => updateView({ fileQuery: '' })}
                      style={{ color: 'var(--text-muted)' }}
                    >
                      <X className="h-3 w-3" />
                    </button>
                  )}
                </div>
                <div ref={railRef} className="min-h-0 flex-1 overflow-y-auto p-1.5">
                  {fileQuery.trim() ? (
                    filteredSearchFiles.length === 0 ? (
                      <div className="px-2 py-6 text-center text-xs" style={{ color: 'var(--text-muted)' }}>
                        无匹配文件
                      </div>
                    ) : (
                      filteredSearchFiles.map((p) => {
                        const active = selectedFilePath === p
                        return (
                          <button
                            key={p}
                            type="button"
                            onClick={() => {
                              updateView({ selectedFilePath: p })
                              setHighlightLine(null)
                            }}
                            className="flex w-full flex-col rounded-md px-2 py-1.5 text-left transition-colors hover:bg-[var(--bg-hover)]"
                            style={{
                              backgroundColor: active ? 'var(--sidebar-active-bg, var(--bg-active))' : 'transparent',
                              color: active ? 'var(--text-primary)' : 'var(--text-secondary)',
                            }}
                            title={p}
                          >
                            <span className="truncate text-xs font-medium">{p.split('/').pop()}</span>
                            <span className="truncate font-mono text-[10px]" style={{ color: 'var(--text-muted)' }}>
                              {p}
                            </span>
                          </button>
                        )
                      })
                    )
                  ) : (
                    renderTree(treeEntries)
                  )}
                </div>
              </>
            )}
            </div>
            <div
              role="separator"
              aria-orientation="vertical"
              data-resizing={railResizing ? 'true' : undefined}
              onMouseDown={startRailResize}
              onDoubleClick={() => {
                updateView({ railWidth: 240 })
                try {
                  localStorage.setItem('aio_code_rail_width_v1', '240')
                } catch {
                  // ignore
                }
              }}
              className="group/rail-edge aio-resize-gutter aio-resize-gutter-col shrink-0"
              title="拖拽调整文件栏宽度（双击还原）"
            >
              <button
                type="button"
                onMouseDown={(e) => e.stopPropagation()}
                onDoubleClick={(e) => e.stopPropagation()}
                onClick={(e) => {
                  e.stopPropagation()
                  updateView({ railCollapsed: true })
                }}
                aria-label="收起文件侧栏"
                className="aio-edge-toggle absolute left-1/2 top-1/2 z-20 -translate-x-1/2 -translate-y-1/2 rounded-full opacity-0 group-hover/rail-edge:opacity-100 focus-visible:opacity-100"
                title="收起文件侧栏"
              >
                <ChevronLeft className="h-3 w-3" />
              </button>
            </div>
          </>
        )}

        {/* Right Code / Diff / Markdown Preview Area */}
        <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
          <div ref={bodyRef} className="min-h-0 flex-1 overflow-auto font-mono text-[12.5px] leading-[1.68]">
            {tab === 'diff' ? (
              loadingDiff ? (
                <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: 'var(--text-muted)' }}>
                  <Loader2 className="h-4 w-4 animate-spin" />
                  <span>正在加载改动…</span>
                </div>
              ) : !selectedDiffPath || !diffContent ? (
                <div className="flex h-full flex-col items-center justify-center gap-2 p-6 text-center text-xs" style={{ color: 'var(--text-muted)' }}>
                  <FileDiff className="h-6 w-6 opacity-35" />
                  <span>{visibleChanges.length === 0 ? '当前没有未提交的业务代码改动' : '选择文件查看代码改动'}</span>
                </div>
              ) : diffViewMode === 'preview' && activeIsMd ? (
                <div className="select-text px-6 py-5 font-sans">
                  <FormattedMarkdown text={diffContent.modified} rootDir={rootDir} documentPath={selectedDiffPath} />
                </div>
              ) : diffViewMode === 'source' ? (
                <div className="select-text py-3">
                  {diffContent.modified.replace(/\r\n/g, '\n').split('\n').map((ln, idx) => {
                    const hl = highlightCodeLine(ln, activeLang)
                    return (
                      <div key={idx} className="flex px-3">
                        <span
                          className="mr-3.5 w-9 shrink-0 select-none text-right text-[11px] tabular-nums opacity-55"
                          style={{ color: 'var(--text-muted)' }}
                        >
                          {idx + 1}
                        </span>
                        {hl ? (
                          <span
                            className={`hljs min-w-0 flex-1 ${lineWrapCls}`}
                            dangerouslySetInnerHTML={{ __html: hl }}
                          />
                        ) : (
                          <span className={`min-w-0 flex-1 ${lineWrapCls}`} style={{ color: 'var(--text-primary)' }}>
                            {ln || ' '}
                          </span>
                        )}
                      </div>
                    )
                  })}
                </div>
              ) : (
                <div className="select-text py-2">
                  {diffLines.map((ln, idx) => {
                    if (ln.kind === 'sep') {
                      return (
                        <button
                          key={`sep-${idx}`}
                          type="button"
                          onClick={() => updateView({ onlyChangedHunks: false })}
                          className="my-1.5 flex w-full items-center gap-2 border-y px-4 py-1 text-left font-sans text-[11px] transition-colors hover:bg-[var(--bg-hover)]"
                          style={{
                            borderColor: 'var(--border-subtle)',
                            backgroundColor: 'var(--bg-shell)',
                            color: 'var(--text-muted)',
                          }}
                          title="点击展开完整上下文"
                        >
                          <span>··· 折叠了 {ln.skipped} 行未改动代码（点击展开全文）</span>
                        </button>
                      )
                    }
                    const bg =
                      ln.kind === 'add'
                        ? 'rgba(22, 163, 74, 0.085)'
                        : ln.kind === 'del'
                          ? 'rgba(225, 29, 72, 0.085)'
                          : 'transparent'
                    const barColor =
                      ln.kind === 'add'
                        ? 'rgba(22, 163, 74, 0.55)'
                        : ln.kind === 'del'
                          ? 'rgba(225, 29, 72, 0.55)'
                          : 'transparent'
                    const sign = ln.kind === 'add' ? '+' : ln.kind === 'del' ? '-' : ' '
                    const signColor =
                      ln.kind === 'add'
                        ? '#16a34a'
                        : ln.kind === 'del'
                          ? '#e11d48'
                          : 'var(--text-muted)'
                    const hl = highlightCodeLine(ln.text, activeLang)
                    const lineNo = ln.newNo ?? ln.oldNo ?? 0
                    const lineComments = selectedDiffPath
                      ? comments.filter((c) => c.path === selectedDiffPath && c.line === lineNo)
                      : []
                    const isDraftingHere =
                      Boolean(draftLine && selectedDiffPath && draftLine.path === selectedDiffPath && draftLine.line === lineNo)
                    return (
                      <div key={idx}>
                        <div
                          className="group/line flex border-l-[3px] pr-3 pl-2"
                          style={{ backgroundColor: bg, borderLeftColor: barColor }}
                        >
                          <span
                            className="w-8 shrink-0 select-none pr-1.5 text-right text-[11px] tabular-nums opacity-50"
                            style={{ color: 'var(--text-muted)' }}
                          >
                            {ln.oldNo ?? ''}
                          </span>
                          <span
                            className="w-8 shrink-0 select-none pr-1 text-right text-[11px] tabular-nums opacity-50"
                            style={{ color: 'var(--text-muted)' }}
                          >
                            {ln.newNo ?? ''}
                          </span>
                          {taskId && selectedDiffPath && lineNo > 0 ? (
                            <button
                              type="button"
                              onClick={() => {
                                updateView({
                                  draftLine: { path: selectedDiffPath, line: lineNo, snippet: ln.text.trim() },
                                  draftComment: '',
                                })
                              }}
                              title={`在第 ${lineNo} 行添加行内评审批注`}
                              className="mr-1 flex h-4 w-4 shrink-0 items-center justify-center self-center rounded opacity-0 transition-opacity hover:bg-[var(--accent-soft)] group-hover/line:opacity-100"
                              style={{ color: 'var(--accent)' }}
                            >
                              <MessageSquarePlus className="h-3 w-3" />
                            </button>
                          ) : (
                            <span className="w-4 shrink-0" />
                          )}
                          <span
                            className="w-4 shrink-0 select-none text-center font-semibold"
                            style={{ color: signColor }}
                          >
                            {sign}
                          </span>
                          {hl ? (
                            <span
                              className={`hljs min-w-0 flex-1 ${lineWrapCls}`}
                              dangerouslySetInnerHTML={{ __html: hl }}
                            />
                          ) : (
                            <span className={`min-w-0 flex-1 ${lineWrapCls}`} style={{ color: 'var(--text-primary)' }}>
                              {ln.text || ' '}
                            </span>
                          )}
                        </div>
                        {lineComments.map((c) => (
                          <div
                            key={c.id}
                            className="mx-3 my-1 flex items-start justify-between gap-2 rounded-lg border px-3 py-1.5 font-sans text-[12px]"
                            style={{
                              backgroundColor: 'var(--accent-soft)',
                              borderColor: 'var(--accent)',
                              color: 'var(--text-primary)',
                            }}
                          >
                            <div className="min-w-0 flex-1">
                              <span className="mr-1.5 font-mono text-[10.5px] font-semibold" style={{ color: 'var(--accent)' }}>
                                L{c.line}
                              </span>
                              <span>{c.comment}</span>
                            </div>
                            <button
                              type="button"
                              onClick={() => updateView({ comments: comments.filter((item) => item.id !== c.id) })}
                              className="rounded p-0.5 text-rose-500 hover:bg-rose-500/10"
                              title="移除批注"
                            >
                              <Trash2 className="h-3 w-3" />
                            </button>
                          </div>
                        ))}
                        {isDraftingHere && (
                          <div
                            className="mx-3 my-1.5 flex items-center gap-2 rounded-lg border p-2 font-sans text-[12px]"
                            style={{
                              backgroundColor: 'var(--bg-elevated)',
                              borderColor: 'var(--accent)',
                            }}
                          >
                            <input
                              autoFocus
                              value={draftComment}
                              onChange={(e) => updateView({ draftComment: e.target.value })}
                              onKeyDown={(e) => {
                                if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
                                  e.preventDefault()
                                  addInlineComment()
                                } else if (e.key === 'Escape') {
                                  updateView({ draftLine: null })
                                }
                              }}
                              placeholder={`批注 ${selectedDiffPath}:${lineNo}（Enter 保存）…`}
                              className="min-w-0 flex-1 bg-transparent outline-none"
                              style={{ color: 'var(--text-primary)' }}
                            />
                            <button
                              type="button"
                              onClick={addInlineComment}
                              disabled={!draftComment.trim()}
                              className="aio-btn-primary rounded-md px-2.5 py-1 text-[11px] font-medium disabled:opacity-40"
                            >
                              添加
                            </button>
                            <button
                              type="button"
                              onClick={() => updateView({ draftLine: null })}
                              className="rounded-md px-2 py-1 text-[11px] hover:bg-[var(--bg-hover)]"
                              style={{ color: 'var(--text-muted)' }}
                            >
                              取消
                            </button>
                          </div>
                        )}
                      </div>
                    )
                  })}
                </div>
              )
            ) : selectedFilePath && isImagePath(selectedFilePath) && client ? (
              <ImagePreview key={selectedFilePath} src={client.fsImageURL(selectedFilePath, rootDir)} alt={selectedFilePath} />
            ) : loadingFile ? (
              <div className="flex h-full items-center justify-center gap-2 text-xs" style={{ color: 'var(--text-muted)' }}>
                <Loader2 className="h-4 w-4 animate-spin" />
                <span>正在读取文件…</span>
              </div>
            ) : !selectedFilePath || !fileContent ? (
              <div className="flex h-full flex-col items-center justify-center gap-2 p-6 text-center text-xs" style={{ color: 'var(--text-muted)' }}>
                <FileCode2 className="h-6 w-6 opacity-35" />
                <span>从左侧选择项目文件浏览代码</span>
              </div>
            ) : fileContent.binary ? (
              <div className="p-6 text-xs" style={{ color: 'var(--text-muted)' }}>
                二进制文件暂不支持文本预览
              </div>
            ) : mdPreview && activeIsMd ? (
              <div className="select-text px-6 py-5 font-sans">
                <FormattedMarkdown text={fileContent.content} rootDir={rootDir} documentPath={selectedFilePath} />
              </div>
            ) : (
              <div className="select-text py-3">
                {fileContent.content.replace(/\r\n/g, '\n').split('\n').map((ln, idx) => {
                  const lineNo = idx + 1
                  const isTarget = highlightLine === lineNo
                  const hl = highlightCodeLine(ln, activeLang)
                  return (
                    <div
                      key={lineNo}
                      ref={isTarget ? targetLineRef : undefined}
                      className="flex px-3"
                      style={{
                        backgroundColor: isTarget ? 'var(--accent-soft)' : 'transparent',
                      }}
                    >
                      <span
                        className="mr-3.5 w-9 shrink-0 select-none text-right text-[11px] tabular-nums opacity-55"
                        style={{ color: isTarget ? 'var(--accent)' : 'var(--text-muted)' }}
                      >
                        {lineNo}
                      </span>
                      {hl ? (
                        <span
                          className={`hljs min-w-0 flex-1 ${lineWrapCls}`}
                          dangerouslySetInnerHTML={{ __html: hl }}
                        />
                      ) : (
                        <span className={`min-w-0 flex-1 ${lineWrapCls}`} style={{ color: 'var(--text-primary)' }}>
                          {ln || ' '}
                        </span>
                      )}
                    </div>
                  )
                })}
              </div>
            )}
          </div>

          {(comments.length > 0 || reviewNotice) && tab === 'diff' && (
            <div
              className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t px-3 py-2 text-xs"
              style={{
                backgroundColor: 'var(--bg-chrome)',
                borderColor: 'var(--border-subtle)',
              }}
            >
              <div className="flex min-w-0 items-center gap-2">
                {comments.length > 0 && (
                  <span className="font-medium" style={{ color: 'var(--accent)' }}>
                    已添加 {comments.length} 条行内批注
                  </span>
                )}
                {reviewNotice && (
                  <span className="truncate text-[11.5px]" style={{ color: 'var(--text-secondary)' }}>
                    {reviewNotice}
                  </span>
                )}
              </div>
              {comments.length > 0 && taskRuns.length > 0 && (
                <div className="flex shrink-0 items-center gap-1.5">
                  <select
                    aria-label="选择处理成员"
                    value={reviewRunId}
                    onChange={(e) => updateView({ reviewRunId: e.target.value })}
                    className="rounded-md border px-2 py-1 text-[11.5px] outline-none"
                    style={{
                      backgroundColor: 'var(--bg-canvas)',
                      borderColor: 'var(--border-subtle)',
                      color: 'var(--text-primary)',
                    }}
                  >
                    {taskRuns.map((r) => (
                      <option key={r.id} value={r.id}>
                        {runLabel(r)}
                      </option>
                    ))}
                  </select>
                  <button
                    type="button"
                    disabled={submittingReview}
                    onClick={() => void sendReviewOrFix('fix')}
                    className="aio-btn-primary inline-flex items-center gap-1 rounded-md px-2.5 py-1 text-[11.5px] font-medium disabled:opacity-40"
                  >
                    <Send className="h-3 w-3" />
                    发送批注并修复
                  </button>
                  <button
                    type="button"
                    disabled={submittingReview}
                    onClick={() => void sendReviewOrFix('review')}
                    className="rounded-md border px-2 py-1 text-[11.5px] hover:bg-[var(--bg-hover)] disabled:opacity-40"
                    style={{ borderColor: 'var(--border-subtle)', color: 'var(--text-secondary)' }}
                  >
                    拉评审
                  </button>
                  <button
                    type="button"
                    onClick={() => updateView({ comments: [] })}
                    className="rounded-md px-1.5 py-1 text-[11px] hover:bg-[var(--bg-hover)]"
                    style={{ color: 'var(--text-muted)' }}
                  >
                    清空
                  </button>
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  )
}
