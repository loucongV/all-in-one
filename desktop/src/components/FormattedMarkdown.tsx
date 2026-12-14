import { createContext, isValidElement, memo, useContext, useMemo, useState, type ReactNode } from 'react'
import ReactMarkdown, { type Components } from 'react-markdown'
import rehypeHighlight from 'rehype-highlight'
import remarkGfm from 'remark-gfm'
import { Check, Copy, FileCode2, Folder, Image as ImageIcon, ImageOff } from 'lucide-react'
import { useAppStore } from '../stores/appStore'
import type { FilePreviewTarget } from '../types'
import { hasDirectorySuffix, isAbsolutePath } from '../utils/previewPath'
import { documentDirectory, isImagePath } from './ImagePreview'

interface MarkdownMedia {
  rootDir?: string
  documentPath?: string
  onOpenPath?: (target: FilePreviewTarget) => void
  onLightbox?: (url: string) => void
}

const MediaContext = createContext<MarkdownMedia>({})

function extractText(node: ReactNode): string {
  if (typeof node === 'string' || typeof node === 'number') return String(node)
  if (Array.isArray(node)) return node.map(extractText).join('')
  if (isValidElement<{ children?: ReactNode }>(node)) {
    return extractText(node.props.children)
  }
  return ''
}

export function parseFileHref(rawHref: string): {
  path: string
  line?: number
  endLine?: number
} {
  // Strip URL metadata before decoding so %23 and %3F in filenames survive.
  const location = rawHref.match(/#L\d+(?:-L?\d+)?$/i)?.[0] ?? ''
  let clean = rawHref.replace(/^file:\/\//i, '').split(/[?#]/, 1)[0] + location
  try {
    clean = decodeURIComponent(clean)
  } catch {
    // keep raw if malformed percent-encoding
  }

  let line: number | undefined
  let endLine: number | undefined

  // Match #L10-L20 or #L10
  const hashMatch = /#L(\d+)(?:-L?(\d+))?$/i.exec(clean)
  if (hashMatch) {
    line = Number(hashMatch[1])
    if (hashMatch[2]) endLine = Number(hashMatch[2])
    clean = clean.slice(0, hashMatch.index)
  } else {
    // Match :10 or :10-20 or :10:5
    const colonMatch = /:(\d+)(?:[-:](\d+))?$/.exec(clean)
    if (colonMatch) {
      line = Number(colonMatch[1])
      if (colonMatch[2] && colonMatch[0].includes('-')) {
        endLine = Number(colonMatch[2])
      }
      clean = clean.slice(0, colonMatch.index)
    }
  }
  return { path: clean, line, endLine }
}

/**
 * Repair legacy mid-token `\n<truncated N bytes>\n` artifacts that leave an unclosed backtick
 * or a severed `[file](file://...)` link, and linkify bare `file:///...` URLs without double-wrapping.
 */
function preprocessMarkdown(raw: string): string {
  let out = raw

  if (out.includes('<truncated ')) {
    // 1. Repair broken link fragments immediately following `<truncated N bytes>`
    //    e.g. `<truncated 6240 bytes>\neConditions.tsx](file:///.../RiskRuleConditions.tsx#L8-L35)`
    out = out.replace(
      /(\s*<truncated\s+\d+\s+bytes>\s*)([^\s[\]()]+)\]\((file:\/\/[^)\s]+)\)/g,
      (_m, trunc, _frag, href) => {
        const parsed = parseFileHref(href)
        const base = parsed.path.split('/').pop() || parsed.path
        const suffix = parsed.line
          ? `#L${parsed.line}${parsed.endLine ? `-L${parsed.endLine}` : ''}`
          : ''
        return `${trunc}[${base}${suffix}](${href})`
      },
    )

    // 2. Balance any unclosed inline backtick opened in the same paragraph before `<truncated N bytes>`
    out = out.replace(/\s*<truncated\s+(\d+)\s+bytes>\s*/g, (match, bytes, offset, full) => {
      const paraStart = Math.max(0, full.lastIndexOf('\n\n', offset))
      const segment = full.slice(paraStart, offset)
      // Count single inline backticks (ignoring fenced ``` blocks)
      const singleTicks = segment.replace(/```+/g, '').match(/`/g)?.length ?? 0
      const closer = singleTicks % 2 === 1 ? '`' : ''
      void match
      return `${closer} …（略 ${bytes} 字节）… `
    })
  }

  // 3. Linkify bare `file:///...` URLs that are NOT already inside a Markdown link `](file:///...)`
  out = out.replace(/(?<!\]\()(?<=^|[\s(（：:])(file:\/\/\/[^\s)）\]>]+)/g, (href) => {
    const parsed = parseFileHref(href)
    const base = parsed.path.split('/').pop() || parsed.path
    const suffix = parsed.line
      ? `#L${parsed.line}${parsed.endLine ? `-L${parsed.endLine}` : ''}`
      : ''
    return `[${base}${suffix}](${href})`
  })

  return out
}

function CodeBlockCard({
  lang,
  rawCode,
  children,
}: {
  lang: string
  rawCode: string
  children: ReactNode
}) {
  const [copied, setCopied] = useState(false)

  return (
    <div className="aio-code-block my-3 overflow-hidden rounded-xl border">
      <div className="aio-code-header flex items-center justify-between border-b px-3.5 py-1.5">
        <span className="font-mono text-[11px] font-medium tracking-wide">
          {lang || 'text'}
        </span>
        <button
          type="button"
          onClick={() => {
            void navigator.clipboard?.writeText(rawCode)
            setCopied(true)
            window.setTimeout(() => setCopied(false), 1500)
          }}
          className="flex items-center gap-1 rounded-md px-1.5 py-0.5 text-[11px] transition-colors hover:bg-[var(--bg-hover)]"
          style={{ color: 'var(--text-secondary)' }}
        >
          {copied ? (
            <Check className="h-3 w-3 text-emerald-500" />
          ) : (
            <Copy className="h-3 w-3 opacity-75" />
          )}
          <span>{copied ? '已复制' : '复制'}</span>
        </button>
      </div>
      <pre className="aio-code-pre overflow-x-auto px-4 py-3 text-[13px] leading-[1.65]">
        {children}
      </pre>
    </div>
  )
}

function safeUrlTransform(url: string): string {
  const trimmed = url.trim()
  if (!trimmed) return ''
  if (/^(javascript|vbscript|data):/i.test(trimmed)) return ''
  if (
    trimmed.startsWith('http://') ||
    trimmed.startsWith('https://') ||
    trimmed.startsWith('mailto:') ||
    trimmed.startsWith('file://') ||
    trimmed.startsWith('#') ||
    trimmed.startsWith('/') ||
    !trimmed.includes(':') ||
    /^[a-zA-Z0-9_./-]+:\d+/.test(trimmed)
  ) {
    return trimmed
  }
  return ''
}

function resolveDocumentPath(path: string, documentPath?: string) {
  if (!documentPath || isAbsolutePath(path)) return path
  // Keep the workspace root separate. The file API resolves ../ within it.
  return documentDirectory(documentPath) + path
}

function localImagePath(url: string, documentPath?: string) {
  if (!url || /^(?:https?:)?\/\//i.test(url) || url.startsWith('#')) return
  const { path } = parseFileHref(url.split(/[?#]/, 1)[0])
  if (isImagePath(path)) return resolveDocumentPath(path, documentPath)
}

function MarkdownImage({ src, alt, title }: { src?: string; alt?: string; title?: string }) {
  const { rootDir, documentPath, onLightbox } = useContext(MediaContext)
  const client = useAppStore((state) => state.client)
  const [failedURL, setFailedURL] = useState('')
  const path = localImagePath(src || '', documentPath)
  const url = path ? client?.fsImageURL(path, rootDir) : src
  const label = alt || path?.split('/').pop() || '图片'
  if (!url || failedURL === url) {
    return (
      <span className="inline-flex items-center gap-1.5 text-xs text-[var(--text-secondary)]">
        <ImageOff className="h-3.5 w-3.5" />{label} · 无法加载图片
      </span>
    )
  }
  const image = (
    <img
      src={url}
      alt={label}
      title={title}
      className="max-h-[65vh] max-w-full rounded-lg object-contain"
      loading="lazy"
      decoding="async"
      referrerPolicy="no-referrer"
      onError={() => setFailedURL(url)}
    />
  )
  if (!onLightbox) return image
  return (
    <button
      type="button"
      aria-label={`放大查看 · ${label}`}
      className="inline-block max-w-full cursor-zoom-in rounded-lg align-middle"
      onClick={() => onLightbox(url)}
    >
      {image}
    </button>
  )
}

const markdownComponents: Components = {
  img: MarkdownImage,
  pre({ children }) {
    let lang = ''
    let rawCode = ''
    if (isValidElement<{ className?: string; children?: ReactNode }>(children)) {
      const cls = children.props.className || ''
      const m = /language-([a-zA-Z0-9_+-]+)/.exec(cls)
      if (m) lang = m[1]
      rawCode = extractText(children.props.children).replace(/\n$/, '')
    } else {
      rawCode = extractText(children).replace(/\n$/, '')
    }
    return (
      <CodeBlockCard lang={lang} rawCode={rawCode}>
        {children}
      </CodeBlockCard>
    )
  },

  code({ className, children, ...rest }) {
    const isBlock = Boolean(className && /(?:language-|hljs)/.test(className))
    if (isBlock) {
      return (
        <code className={className} {...rest}>
          {children}
        </code>
      )
    }
    const raw = extractText(children).trim()
    if (/^https?:\/\/[^\s]+$/i.test(raw)) {
      return (
        <a
          href={raw}
          target="_blank"
          rel="noopener noreferrer"
          className="aio-inline-code cursor-pointer underline decoration-current/40 hover:decoration-current"
          style={{ color: 'var(--accent)' }}
          title={`在新标签页打开 ${raw}`}
        >
          {raw}
        </a>
      )
    }
    return (
      <code className="aio-inline-code" {...rest}>
        {children}
      </code>
    )
  },

  a: function MarkdownLink({ href, children, node }) {
    const { rootDir, documentPath, onOpenPath } = useContext(MediaContext)
    const url = (href || '').trim()
    if (!url) {
      return <span>{children}</span>
    }
    const linkedImage = node?.children.some((child) => child.type === 'element' && child.tagName === 'img')
    const content = linkedImage ? <MediaContext.Provider value={{ rootDir, documentPath }}>{children}</MediaContext.Provider> : children
    const isExternal = /^(?:https?:)?\/\//i.test(url) || /^mailto:/i.test(url)
    if (url.startsWith('file://') || (!isExternal && !url.startsWith('#'))) {
      const imagePath = localImagePath(url, documentPath)
      const parsed = parseFileHref(url)
      const path = imagePath || resolveDocumentPath(parsed.path, documentPath)
      const directory = hasDirectorySuffix(path)
      const Icon = directory ? Folder : imagePath ? ImageIcon : FileCode2
      const action = directory ? '浏览文件夹' : imagePath ? '预览图片' : '预览'
      return (
        <a
          href={url}
          title={`${action} · ${path}${parsed.line ? ` (L${parsed.line})` : ''}`}
          onClick={(e) => {
            e.preventDefault()
            // Do not open file preview if the user just dragged to select text
            const sel = window.getSelection()?.toString()
            if (sel && sel.length > 0) return
            const open = onOpenPath ?? useAppStore.getState().openFilePreview
            open({ ...parsed, path, rootDir })
          }}
          className={linkedImage ? 'inline-block max-w-full' : 'aio-file-chip cursor-pointer select-text no-underline'}
        >
          {!linkedImage && <Icon className="h-3 w-3 shrink-0 opacity-80" />}
          <span>{content}</span>
        </a>
      )
    }
    return (
      <a
        href={url}
        target="_blank"
        rel="noopener noreferrer"
        className="aio-md-link"
      >
        {content}
      </a>
    )
  },

  table({ children }) {
    return (
      <div className="aio-md-table-wrap my-3 overflow-x-auto rounded-xl border">
        <table className="aio-md-table w-full border-collapse text-left">
          {children}
        </table>
      </div>
    )
  },
}

// Hoist plugin arrays as stable module-level references & disable expensive 30-language auto-detect
// so typing or parent updates NEVER trigger full Markdown/highlight.js re-parses!
const REMARK_PLUGINS = [remarkGfm]
const REHYPE_PLUGINS: Parameters<typeof ReactMarkdown>[0]['rehypePlugins'] = [
  [rehypeHighlight, { detect: false, ignoreMissing: true }],
]

export const FormattedMarkdown = memo(function FormattedMarkdown({ text, rootDir, documentPath, onLightbox, onOpenPath }: MarkdownMedia & { text: string }) {
  const prepared = useMemo(() => preprocessMarkdown(text), [text])
  const media = useMemo(() => ({ rootDir, documentPath, onLightbox, onOpenPath }), [rootDir, documentPath, onLightbox, onOpenPath])
  return (
    <MediaContext.Provider value={media}>
      <div className="aio-prose">
        <ReactMarkdown
          remarkPlugins={REMARK_PLUGINS}
          rehypePlugins={REHYPE_PLUGINS}
          urlTransform={safeUrlTransform}
          components={markdownComponents}
        >
          {prepared}
        </ReactMarkdown>
      </div>
    </MediaContext.Provider>
  )
})
