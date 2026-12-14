import { useState } from 'react'
import { ImageOff } from 'lucide-react'

export function isImagePath(path: string) {
  return /\.(png|jpe?g|webp|gif|svg)$/i.test(path)
}

export function documentDirectory(path: string, root = '') {
  const normalized = path.replace(/\\/g, '/')
  const directory = normalized.slice(0, normalized.lastIndexOf('/') + 1)
  if (!directory || !root || /^(?:[A-Za-z]:)?\//.test(directory)) return directory || root
  return `${root}/${directory}`
}

export function ImagePreview({ src, alt }: { src: string; alt: string }) {
  const [original, setOriginal] = useState(false)
  const [failed, setFailed] = useState(false)
  if (failed) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 px-4 font-sans text-xs text-[var(--text-secondary)]">
        <ImageOff className="h-5 w-5" />
        <span>无法加载图片，请检查文件是否存在且不超过 20 MB。</span>
        <button type="button" className="text-[var(--accent)] hover:underline" onClick={() => setFailed(false)}>
          重新加载
        </button>
      </div>
    )
  }
  const action = original ? '适应窗口' : '查看原始尺寸'
  return (
    <div className="flex h-full overflow-auto p-4">
      <button
        type="button"
        className={original ? 'm-auto shrink-0 cursor-zoom-out' : 'm-auto min-h-0 max-h-full max-w-full cursor-zoom-in'}
        title={action}
        aria-label={`${action} · ${alt}`}
        onClick={() => setOriginal(!original)}
      >
        <img
          src={src}
          alt={alt}
          className={original ? 'max-w-none' : 'max-h-full max-w-full object-contain'}
          onError={() => setFailed(true)}
        />
      </button>
    </div>
  )
}
